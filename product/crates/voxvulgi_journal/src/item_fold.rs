//! Item fold (WP-0364, VV-0364-TD-010): the facts of a safety copy per source item, for restore
//! and `vv`.
//!
//! Values are the last non-void value per (item, kind), a repair line counting under the kind that
//! owns its field, exactly as [`crate::fold`]. The identity of an item is folded from all of its
//! value and repair lines, not taken from one line: per key field (`hash`, `service`, `media_id`,
//! `media_path`) the latest non-null value. So a note line written with hash null (every WP-0359
//! line) gets the hash of a later `item.hash` line of the same `item_id`.
//!
//! Lines may be pushed with or without their void lines: a void line removes the value it names
//! when [`ItemFolder::finish`] runs (voids only name earlier lines), so pushing every line of a
//! journal and pushing what [`crate::fold_source`] visits give the same facts.

use crate::fold::FoldValue;
use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

/// What the safety copy knows of one source item (the item id of the profile that wrote it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SourceIdentity {
    pub item_id: String,
    pub hash: Option<String>,
    pub service: Option<String>,
    pub media_id: Option<String>,
    pub media_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemFacts {
    pub identity: SourceIdentity,
    pub values: BTreeMap<EntryKind, FoldValue>,
}

#[derive(Default)]
pub struct ItemFolder {
    voided: BTreeSet<u64>,
    items: BTreeMap<String, (SourceIdentity, BTreeMap<EntryKind, Vec<FoldValue>>)>,
}

fn key_text(line: &Line, field: &str) -> Option<String> {
    line.key.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl ItemFolder {
    /// Take one line (in seq order). Checkpoints and lines without an `item_id` carry no item fact.
    pub fn push(&mut self, line: &Line) {
        let kind = match line.kind {
            EntryKind::Void => {
                if let Some(of) = line.key.get("of_seq").and_then(Value::as_u64) {
                    self.voided.insert(of);
                }
                return;
            }
            EntryKind::Checkpoint => return,
            EntryKind::Repair => match value_kind_for_field(&line.field) {
                Some(kind) => kind,
                None => return,
            },
            kind => kind,
        };
        let Some(item_id) = key_text(line, "item_id") else { return };
        let (identity, values) = self.items.entry(item_id.clone()).or_insert_with(|| {
            (SourceIdentity { item_id, ..SourceIdentity::default() }, BTreeMap::new())
        });
        for (field, slot) in [
            ("hash", &mut identity.hash),
            ("service", &mut identity.service),
            ("media_id", &mut identity.media_id),
            ("media_path", &mut identity.media_path),
        ] {
            if let Some(value) = key_text(line, field) {
                *slot = Some(value);
            }
        }
        values.entry(kind).or_default().push(FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() });
    }

    /// The facts per source item id: the last value per kind that no void line names. Items left
    /// without any value are not listed.
    pub fn finish(self) -> BTreeMap<String, ItemFacts> {
        let voided = self.voided;
        self.items
            .into_iter()
            .filter_map(|(item_id, (identity, values))| {
                let values: BTreeMap<EntryKind, FoldValue> = values
                    .into_iter()
                    .filter_map(|(kind, history)| history.into_iter().rev().find(|v| !voided.contains(&v.seq)).map(|v| (kind, v)))
                    .collect();
                (!values.is_empty()).then_some((item_id, ItemFacts { identity, values }))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{decode_line, encode_line, line_sha256, ZERO_PREV};
    use crate::source::{check_source, fold_source};
    use crate::test_support::{hidden, note, test_dir};
    use crate::{fold, Fold};
    use serde_json::json;
    use std::fs;
    use std::path::Path;
    use voxvulgi_kernel::EntryDraft;

    fn as_fold(facts: &BTreeMap<String, ItemFacts>) -> Fold {
        let mut out = Fold::new();
        for (item, f) in facts {
            for (kind, value) in &f.values {
                out.insert((*kind, item.clone(), kind.field().unwrap().to_owned()), value.clone());
            }
        }
        out
    }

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

    #[test]
    fn wp0364_item_fold_equals_fold_on_evidence() {
        // A copy of the WP-0359 evidence journal in this test's own folder (never read in place for
        // writing; the evidence folder is only read by fs::copy).
        let evidence = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../desktop/build_target/tool_artifacts/wp_runs/WP-0359/d1d2_rerun/p08_replay/journal_primary");
        let segment = evidence.join("sbj_00000001.jsonl");
        assert!(segment.exists(), "evidence journal at {}", segment.display());
        let dir = test_dir("evidence_copy");
        fs::copy(&segment, dir.join("sbj_00000001.jsonl")).unwrap();
        let summary = check_source(&dir, u64::MAX).unwrap();
        assert!(summary.damage.is_none() && !summary.torn_tail);
        assert_eq!(summary.last_good_seq, 156);
        assert_eq!(summary.lines_per_kind.get("checkpoint"), Some(&3));
        assert_eq!(summary.lines_per_kind.get("item.hidden_everywhere"), Some(&54));
        assert_eq!(summary.lines_per_kind.get("note.text"), Some(&99));
        assert_eq!(summary.bound_store_id, None, "written before WP-0364");
        let all: Vec<Line> = complete(&dir.join("sbj_00000001.jsonl"));
        // pass 2 lines folded by item equal journal::fold of every line
        let mut folder = ItemFolder::default();
        fold_source(&dir, &summary, &mut |l| folder.push(l)).unwrap();
        let facts = folder.finish();
        assert_eq!(as_fold(&facts), fold(&all));
        // every line pushed (voids included) gives the same
        let mut every = ItemFolder::default();
        all.iter().for_each(|l| every.push(l));
        assert_eq!(as_fold(&every.finish()), fold(&all));
        // identities: item ids and verbatim paths, no hash, service or media id (WP-0359 wrote none)
        assert!(!facts.is_empty());
        for (item, f) in &facts {
            assert_eq!(&f.identity.item_id, item);
            assert!(f.identity.hash.is_none() && f.identity.service.is_none() && f.identity.media_id.is_none());
            assert!(f.identity.media_path.as_deref().is_some_and(|p| p.starts_with(r"\\?\")), "{:?}", f.identity.media_path);
        }
    }

    fn complete(path: &Path) -> Vec<Line> {
        let bytes = fs::read(path).unwrap();
        crate::file::complete_lines(&bytes).0.iter().map(|b| decode_line(b).unwrap()).collect()
    }

    #[test]
    fn wp0364_identity_from_later_hash_line() {
        let h = "ab".repeat(32);
        let mut hash_line = note("i1", 2, "");
        hash_line.kind = EntryKind::ItemHash;
        hash_line.field = "hash".into();
        hash_line.after = json!(h);
        hash_line.key.insert("hash".into(), json!(h));
        let mut sourced = hidden("i1", 3, true);
        sourced.key.insert("service".into(), json!("instagram"));
        sourced.key.insert("media_id".into(), json!("m1"));
        sourced.key.insert("media_path".into(), json!(r"\\?\X:\media\one.jpg"));
        let mut later_path = note("i1", 4, "last text");
        later_path.key.insert("media_path".into(), json!(r"\\?\X:\moved\one.jpg"));
        let mut removed = note("i2", 1, "");
        removed.kind = EntryKind::ItemRemoved;
        removed.field = "removed".into();
        removed.after = json!(true);
        let mut void = note("x", 0, "");
        void.kind = EntryKind::Void;
        void.key = serde_json::Map::from_iter([("of_seq".to_string(), json!(4))]);
        void.field = String::new();
        void.after = Value::Null;
        let mut repair = note("i2", 5, "repaired");
        repair.kind = EntryKind::Repair;
        let folded_lines = lines(vec![
            note("i1", 1, "first text"), // 1: written with hash null
            hash_line,                    // 2: the later item.hash line
            sourced,                      // 3
            later_path,                   // 4: voided by 7, its path still names the item
            removed,                      // 5
            repair,                       // 6: repair of i2's note
            void,                         // 7
        ]);
        let mut folder = ItemFolder::default();
        folded_lines.iter().for_each(|l| folder.push(l));
        let facts = folder.finish();
        let i1 = &facts["i1"];
        assert_eq!(
            i1.identity,
            SourceIdentity {
                item_id: "i1".into(),
                hash: Some(h.clone()),
                service: Some("instagram".into()),
                media_id: Some("m1".into()),
                media_path: Some(r"\\?\X:\moved\one.jpg".into()),
            }
        );
        assert_eq!(i1.values[&EntryKind::NoteText].after, json!("first text"), "the void brings back the earlier value");
        assert_eq!(i1.values[&EntryKind::ItemHash].after, json!(h));
        assert_eq!(i1.values[&EntryKind::ItemHidden].seq, 3);
        let i2 = &facts["i2"];
        assert_eq!(i2.values[&EntryKind::ItemRemoved].after, json!(true));
        assert_eq!(i2.values[&EntryKind::NoteText].after, json!("repaired"));
        assert_eq!(as_fold(&facts), fold(&folded_lines));
        // an item whose only value is voided is not listed
        let mut only = ItemFolder::default();
        let mut void = note("x", 0, "");
        void.kind = EntryKind::Void;
        void.key = serde_json::Map::from_iter([("of_seq".to_string(), json!(1))]);
        void.field = String::new();
        void.after = Value::Null;
        lines(vec![note("gone", 1, "x"), void]).iter().for_each(|l| only.push(l));
        assert!(only.finish().is_empty());
    }
}
