//! Item fold (WP-0364, VV-0364-TD-010): the facts of a safety copy per source item, for restore
//! and `vv`.
//!
//! Values are the last non-void value per (item, kind), a repair line counting under the kind that
//! owns its field, exactly as [`crate::fold`]. The identity of an item is folded from all of its
//! value and repair lines, not taken from one line: per key field (`hash`, `service`, `media_id`,
//! `media_path`) the latest non-null value. So a note line written with hash null (every WP-0359
//! line) gets the hash of a later `item.hash` line of the same `item_id`.
//!
//! WP-0360 (VV-0360-TD-011): `tag.link` and `tag.pos` lines fold into `links` of the item of their
//! key, per tag id (the last non-void `linked` and `pos`); they also name the item's identity like
//! every item line. `tag.name` and `tag.state` lines carry no item (see `DefinitionFolder`). An
//! item with links and no other value is listed.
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
    /// WP-0360: the item's links per tag id.
    #[serde(default)]
    pub links: BTreeMap<String, LinkFacts>,
}

/// The folded link of one item to one tag or album: the last `linked` and `pos` values and the
/// tag kind its lines named.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkFacts {
    pub tag_kind: Option<String>,
    pub linked: Option<FoldValue>,
    pub pos: Option<FoldValue>,
}

/// Per tag id: the tag kind and the histories of `linked` and `pos`.
type LinkHistory = BTreeMap<String, (Option<String>, Vec<FoldValue>, Vec<FoldValue>)>;

#[derive(Default)]
pub struct ItemFolder {
    voided: BTreeSet<u64>,
    items: BTreeMap<String, (SourceIdentity, BTreeMap<EntryKind, Vec<FoldValue>>, LinkHistory)>,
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
        if matches!(kind, EntryKind::TagName | EntryKind::TagState) {
            return;
        }
        let tag_id = match kind {
            EntryKind::TagLink | EntryKind::TagPos => match key_text(line, "tag_id") {
                Some(tag_id) => Some(tag_id),
                None => return,
            },
            _ => None,
        };
        let Some(item_id) = key_text(line, "item_id") else { return };
        let (identity, values, links) = self.items.entry(item_id.clone()).or_insert_with(|| {
            (SourceIdentity { item_id, ..SourceIdentity::default() }, BTreeMap::new(), BTreeMap::new())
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
        let value = FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() };
        match tag_id {
            Some(tag_id) => {
                let (tag_kind, linked, pos) = links.entry(tag_id).or_default();
                if let Some(text) = key_text(line, "tag_kind") {
                    *tag_kind = Some(text);
                }
                if kind == EntryKind::TagLink { linked.push(value) } else { pos.push(value) }
            }
            None => values.entry(kind).or_default().push(value),
        }
    }

    /// The facts per source item id: the last value per kind (and per tag, of `linked` and `pos`)
    /// that no void line names. Items left without any value or link are not listed.
    pub fn finish(self) -> BTreeMap<String, ItemFacts> {
        let voided = self.voided;
        let last = |history: Vec<FoldValue>| history.into_iter().rev().find(|v| !voided.contains(&v.seq));
        self.items
            .into_iter()
            .filter_map(|(item_id, (identity, values, links))| {
                let values: BTreeMap<EntryKind, FoldValue> = values
                    .into_iter()
                    .filter_map(|(kind, history)| last(history).map(|v| (kind, v)))
                    .collect();
                let links: BTreeMap<String, LinkFacts> = links
                    .into_iter()
                    .filter_map(|(tag_id, (tag_kind, linked, pos))| {
                        let facts = LinkFacts { tag_kind, linked: last(linked), pos: last(pos) };
                        (facts.linked.is_some() || facts.pos.is_some()).then_some((tag_id, facts))
                    })
                    .collect();
                (!values.is_empty() || !links.is_empty()).then_some((item_id, ItemFacts { identity, values, links }))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{decode_line, encode_line, line_sha256, ZERO_PREV};
    use crate::source::{check_source, fold_source};
    use crate::test_support::{hidden, note, tag_line, test_dir};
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

    const T1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    const T2: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";

    fn void_of(seq: u64) -> EntryDraft {
        let mut void = note("x", 0, "");
        void.kind = EntryKind::Void;
        void.key = serde_json::Map::from_iter([("of_seq".to_string(), json!(seq))]);
        void.field = String::new();
        void.after = Value::Null;
        void
    }

    #[test]
    fn wp0360_item_fold_links() {
        let mut sourced = tag_line(EntryKind::TagLink, Some("i1"), T1, "tag", 1, json!(true));
        sourced.key.insert("hash".into(), json!("ab".repeat(32)));
        let mut repair = tag_line(EntryKind::TagPos, Some("i1"), T2, "album", 5, json!("a3"));
        repair.kind = EntryKind::Repair;
        let folded_lines = lines(vec![
            tag_line(EntryKind::TagName, None, T1, "tag", 1, json!("red")),         // 1: no item
            sourced,                                                               // 2: i1 linked to T1, with a hash
            tag_line(EntryKind::TagLink, Some("i1"), T2, "album", 1, json!(true)), // 3
            tag_line(EntryKind::TagPos, Some("i1"), T2, "album", 1, json!("a0")),  // 4
            tag_line(EntryKind::TagLink, Some("i1"), T1, "tag", 2, json!(false)),  // 5: voided by 6
            void_of(5),                                                            // 6
            repair,                                                                // 7: repair of i1's T2 position
            note("i1", 1, "text"),                                                 // 8
            tag_line(EntryKind::TagLink, Some("i2"), T1, "tag", 1, json!(true)),   // 9: an item with only a link
            tag_line(EntryKind::TagLink, Some("i2"), T1, "tag", 2, json!(false)),  // 10
            tag_line(EntryKind::TagPos, Some("i2"), T2, "album", 3, Value::Null),  // 11: a null position is a fact
            tag_line(EntryKind::TagLink, Some("i3"), T1, "tag", 1, json!(true)),   // 12: voided by 13
            void_of(12),                                                           // 13
        ]);
        let mut folder = ItemFolder::default();
        folded_lines.iter().for_each(|l| folder.push(l));
        let facts = folder.finish();
        assert_eq!(facts.keys().collect::<Vec<_>>(), ["i1", "i2"], "i3's only link is voided");
        let i1 = &facts["i1"];
        assert_eq!(i1.identity.hash, Some("ab".repeat(32)), "link lines name the item's identity");
        assert_eq!(i1.values.keys().collect::<Vec<_>>(), [&EntryKind::NoteText], "links are not item values");
        let t1 = &i1.links[T1];
        assert_eq!((t1.tag_kind.as_deref(), t1.linked.as_ref().map(|v| (v.seq, v.after.clone()))), (Some("tag"), Some((2, json!(true)))), "the void brings back seq 2");
        assert!(t1.pos.is_none());
        let t2 = &i1.links[T2];
        assert_eq!(t2.tag_kind.as_deref(), Some("album"));
        assert_eq!(t2.linked.as_ref().map(|v| v.seq), Some(3));
        assert_eq!(t2.pos.as_ref().map(|v| (v.seq, v.after.clone())), Some((7, json!("a3"))), "a repair of tag_pos is a position");
        let i2 = &facts["i2"];
        assert!(i2.values.is_empty());
        assert_eq!(i2.links[T1].linked.as_ref().map(|v| v.after.clone()), Some(json!(false)));
        assert_eq!(i2.links[T2].pos.as_ref().map(|v| v.after.clone()), Some(Value::Null));
        assert!(i2.links[T2].linked.is_none());
        // the facts agree with journal::fold per subject
        let all = fold(&folded_lines);
        for (item, f) in &facts {
            for (tag, link) in &f.links {
                let subject = format!("{tag}.{item}");
                assert_eq!(link.linked.as_ref(), all.get(&(EntryKind::TagLink, subject.clone(), "linked".into())));
                assert_eq!(link.pos.as_ref(), all.get(&(EntryKind::TagPos, subject, "tag_pos".into())));
            }
        }
        // serialised links carry tag_kind, linked and pos
        let value = serde_json::to_value(&i1.links[T2]).unwrap();
        assert_eq!(value["tag_kind"], json!("album"));
        assert_eq!(value["pos"]["after"], json!("a3"));
    }

    /// The fold of WP-0359 and WP-0364 (before WP-0360): keyed by the line's item_id.
    fn fold_before_wp0360(lines: &[Line]) -> Fold {
        let voided: BTreeSet<u64> = lines.iter().filter(|l| l.kind == EntryKind::Void).filter_map(|l| l.key.get("of_seq").and_then(Value::as_u64)).collect();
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
            out.insert((kind, item.to_owned(), line.field.clone()), FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() });
        }
        out
    }

    #[test]
    fn wp0360_old_journals_fold_unchanged() {
        // Copies of the WP-0359 evidence journal and of a WP-0364 proof journal (profile A's
        // primary, with hashes and a removal), each in this test's own folder; the evidence is only
        // read by fs::copy.
        let runs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/build_target/tool_artifacts/wp_runs");
        let sources = [
            runs.join("WP-0359/d1d2_rerun/p08_replay/journal_primary"),
            runs.join("WP-0364/profiles_evidence/A/journal_primary"),
        ];
        let mut kinds_seen = BTreeSet::new();
        for (i, evidence) in sources.iter().enumerate() {
            assert!(evidence.join("sbj_00000001.jsonl").exists(), "evidence journal at {}", evidence.display());
            let dir = test_dir(&format!("old_journal_{i}"));
            let mut names: Vec<_> = fs::read_dir(evidence).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("sbj_")).collect();
            names.sort();
            let mut all = Vec::new();
            for name in &names {
                fs::copy(evidence.join(name), dir.join(name)).unwrap();
                assert_eq!(fs::read(evidence.join(name)).unwrap(), fs::read(dir.join(name)).unwrap());
                all.extend(complete(&dir.join(name)));
            }
            let summary = check_source(&dir, u64::MAX).unwrap();
            assert!(summary.damage.is_none(), "{:?}", summary.damage);
            assert!(!all.is_empty());
            kinds_seen.extend(all.iter().map(|l| l.kind));
            // the fold by subject equals the fold by item id for every line of these journals
            let now = fold(&all);
            assert_eq!(now, fold_before_wp0360(&all), "{}", evidence.display());
            // the item fold: the same values as the fold, and no links
            let mut folder = ItemFolder::default();
            fold_source(&dir, &summary, &mut |l| folder.push(l)).unwrap();
            let facts = folder.finish();
            assert_eq!(as_fold(&facts), now);
            assert!(facts.values().all(|f| f.links.is_empty()));
            // and no tag definitions
            let mut defs = crate::DefinitionFolder::default();
            all.iter().for_each(|l| defs.push(l));
            assert!(defs.finish().is_empty());
        }
        for kind in [EntryKind::NoteText, EntryKind::ItemHidden, EntryKind::ItemHash, EntryKind::ItemRemoved, EntryKind::Void, EntryKind::Checkpoint] {
            assert!(kinds_seen.contains(&kind), "the copies hold {kind:?} lines");
        }
    }
}
