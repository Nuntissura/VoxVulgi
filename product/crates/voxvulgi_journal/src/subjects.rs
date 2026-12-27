//! Subject definitions (WP-0361, VV-0361-TD-021): the folded `subject.names`, `subject.info`,
//! `subject.state`, `subject.member`, `source.def` and `source.link` lines of a safety copy, and the
//! notes on subjects, for restore and `vv`.
//!
//! As in [`crate::fold`]: the last value per (record, field) that no void line names, a repair line
//! counting under the kind that owns its field. Books (`book.member`, `book.hidden`) fold per item
//! in [`crate::ItemFolder`]. Lines of a kind this build does not know are skipped and counted.
//! Lines may be pushed with or without their void lines (voids only name earlier lines).

use crate::fold::FoldValue;
use crate::item_fold::is_subject_note;
use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

/// What the safety copy knows of one subject.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SubjectFacts {
    pub subject_id: String,
    /// `person`, `group`, `brand` or `other`, from the key of the latest `subject.names` line.
    pub subject_kind: Option<String>,
    /// `[{name, match}]`
    pub names: Option<FoldValue>,
    /// `{kind, begin_date}`
    pub info: Option<FoldValue>,
    /// `active`, `deleted` or `merged:<subject_id>`
    pub state: Option<FoldValue>,
}

/// One person in one group (key `<group_id>.<person_id>`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct MemberFacts {
    pub group_id: String,
    pub person_id: String,
    pub linked: Option<FoldValue>,
}

/// One source (key `source_key`): `def` is `{profile_id, label, via, state}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceFacts {
    pub source_key: String,
    pub service: Option<String>,
    pub profile_link: Option<String>,
    pub def: Option<FoldValue>,
}

/// One source linked to one subject (key `<subject_id>.<source_key>`): `linked` is the flag, or
/// (WP-0373) `{linked, added_by, added_at_ms, added_verified, via, note, listing}` for a link
/// `sourcebook.source.add` made.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceLinkFacts {
    pub subject_id: String,
    pub source_key: String,
    pub service: Option<String>,
    pub profile_link: Option<String>,
    pub linked: Option<FoldValue>,
}

/// The subject records of a safety copy, each map sorted by its key.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SubjectDefinitions {
    pub subjects: BTreeMap<String, SubjectFacts>,
    /// key `<group_id>.<person_id>`
    pub members: BTreeMap<String, MemberFacts>,
    pub sources: BTreeMap<String, SourceFacts>,
    /// key `<subject_id>.<source_key>`
    pub source_links: BTreeMap<String, SourceLinkFacts>,
    /// subject id -> the note text value
    pub subject_notes: BTreeMap<String, FoldValue>,
}

#[derive(Default)]
struct SubjectHistory {
    kind: Option<String>,
    names: Vec<FoldValue>,
    info: Vec<FoldValue>,
    state: Vec<FoldValue>,
}

#[derive(Default)]
pub struct SubjectFolder {
    voided: BTreeSet<u64>,
    subjects: BTreeMap<String, SubjectHistory>,
    members: BTreeMap<String, (String, String, Vec<FoldValue>)>,
    sources: BTreeMap<String, (Option<String>, Option<String>, Vec<FoldValue>)>,
    links: BTreeMap<String, (String, String, Option<String>, Option<String>, Vec<FoldValue>)>,
    notes: BTreeMap<String, Vec<FoldValue>>,
    unknown: u64,
}

fn key_text(line: &Line, field: &str) -> Option<String> {
    line.key.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl SubjectFolder {
    /// Take one line (in seq order). Only the subject kinds and subject notes (and repairs of their
    /// fields) carry a fact; void lines are remembered; unknown kinds are counted.
    pub fn push(&mut self, line: &Line) {
        let kind = match line.kind {
            EntryKind::Void => {
                if let Some(of) = line.key.get("of_seq").and_then(Value::as_u64) {
                    self.voided.insert(of);
                }
                return;
            }
            EntryKind::Unknown(_) => {
                self.unknown += 1;
                return;
            }
            EntryKind::Repair => match value_kind_for_field(&line.field) {
                Some(kind) => kind,
                None => return,
            },
            kind => kind,
        };
        let value = FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() };
        match kind {
            EntryKind::SubjectNames | EntryKind::SubjectInfo | EntryKind::SubjectState => {
                let Some(subject_id) = key_text(line, "subject_id") else { return };
                let history = self.subjects.entry(subject_id).or_default();
                match kind {
                    EntryKind::SubjectNames => {
                        if let Some(text) = key_text(line, "subject_kind") {
                            history.kind = Some(text);
                        }
                        history.names.push(value);
                    }
                    EntryKind::SubjectInfo => history.info.push(value),
                    _ => history.state.push(value),
                }
            }
            EntryKind::SubjectMember => {
                let (Some(group), Some(person)) = (key_text(line, "group_id"), key_text(line, "person_id")) else { return };
                self.members.entry(format!("{group}.{person}")).or_insert_with(|| (group, person, Vec::new())).2.push(value);
            }
            EntryKind::SourceDef => {
                let Some(source_key) = key_text(line, "source_key") else { return };
                let slot = self.sources.entry(source_key).or_default();
                if let Some(service) = key_text(line, "service") {
                    slot.0 = Some(service);
                }
                if let Some(link) = key_text(line, "profile_link") {
                    slot.1 = Some(link);
                }
                slot.2.push(value);
            }
            EntryKind::SourceLink => {
                let (Some(subject), Some(source)) = (key_text(line, "subject_id"), key_text(line, "source_key")) else { return };
                let slot = self
                    .links
                    .entry(format!("{subject}.{source}"))
                    .or_insert_with(|| (subject, source, None, None, Vec::new()));
                if let Some(service) = key_text(line, "service") {
                    slot.2 = Some(service);
                }
                if let Some(link) = key_text(line, "profile_link") {
                    slot.3 = Some(link);
                }
                slot.4.push(value);
            }
            EntryKind::NoteText if is_subject_note(line) => {
                let Some(subject_id) = key_text(line, "subject_id") else { return };
                self.notes.entry(subject_id).or_default().push(value);
            }
            _ => {}
        }
    }

    /// Lines of a kind this build does not know, pushed so far (skipped).
    pub fn unknown_kind_lines(&self) -> u64 {
        self.unknown
    }

    /// The definitions; a record left without any value is not listed.
    pub fn finish(self) -> SubjectDefinitions {
        let voided = self.voided;
        let last = |history: Vec<FoldValue>| history.into_iter().rev().find(|v| !voided.contains(&v.seq));
        let subjects = self
            .subjects
            .into_iter()
            .filter_map(|(subject_id, h)| {
                let facts = SubjectFacts { subject_id: subject_id.clone(), subject_kind: h.kind, names: last(h.names), info: last(h.info), state: last(h.state) };
                (facts.names.is_some() || facts.info.is_some() || facts.state.is_some()).then_some((subject_id, facts))
            })
            .collect();
        let members = self
            .members
            .into_iter()
            .filter_map(|(key, (group_id, person_id, linked))| last(linked).map(|v| (key, MemberFacts { group_id, person_id, linked: Some(v) })))
            .collect();
        let sources = self
            .sources
            .into_iter()
            .filter_map(|(source_key, (service, profile_link, def))| {
                last(def).map(|v| (source_key.clone(), SourceFacts { source_key, service, profile_link, def: Some(v) }))
            })
            .collect();
        let source_links = self
            .links
            .into_iter()
            .filter_map(|(key, (subject_id, source_key, service, profile_link, linked))| {
                last(linked).map(|v| (key, SourceLinkFacts { subject_id, source_key, service, profile_link, linked: Some(v) }))
            })
            .collect();
        let subject_notes = self.notes.into_iter().filter_map(|(id, history)| last(history).map(|v| (id, v))).collect();
        SubjectDefinitions { subjects, members, sources, source_links, subject_notes }
    }
}

/// WP-0361: how many lines are of a kind this build does not know (folds skip them).
pub fn unknown_kind_lines(lines: &[Line]) -> u64 {
    lines.iter().filter(|l| l.kind.is_unknown()).count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{decode_line, encode_line, line_sha256, ZERO_PREV};
    use crate::test_support::{note, subject_line, subject_note};
    use crate::{fold, DefinitionFolder, ItemFolder};
    use serde_json::json;
    use voxvulgi_kernel::EntryDraft;

    const S1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    const G1: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
    const K1: &str = "0123456789abcdef0123456789abcdef";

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

    fn names(subject: &str, kind: &str, rev: u64, list: &[&str]) -> EntryDraft {
        let after = json!(list.iter().map(|n| json!({"name": n, "match": true})).collect::<Vec<_>>());
        subject_line(EntryKind::SubjectNames, &[("subject_id", subject), ("subject_kind", kind)], rev, after)
    }

    #[test]
    fn wp0361_subject_folder_with_voids_and_repairs() {
        let member_key = [("group_id", G1), ("person_id", S1)];
        let source_key = [("source_key", K1), ("service", "youtube"), ("profile_link", "youtube:@odd_youth/shorts")];
        let link_key = [("subject_id", G1), ("source_key", K1), ("service", "youtube"), ("profile_link", "youtube:@odd_youth/shorts")];
        let mut repair = subject_line(EntryKind::SubjectState, &[("subject_id", S1)], 5, json!("active"));
        repair.kind = EntryKind::Repair;
        let all = lines(vec![
            names(S1, "person", 1, &["Summer"]),                                                     // 1
            subject_line(EntryKind::SubjectInfo, &[("subject_id", S1)], 1, json!({"kind": "person", "begin_date": "2004"})), // 2
            subject_line(EntryKind::SubjectState, &[("subject_id", S1)], 1, json!("active")),       // 3
            names(G1, "group", 1, &["ODD YOUTH"]),                                                   // 4
            subject_line(EntryKind::SubjectMember, &member_key, 1, json!(true)),                     // 5
            subject_line(EntryKind::SourceDef, &source_key, 1, json!({"profile_id": null, "label": "ODD YOUTH", "via": "subscription", "state": "listed"})), // 6
            subject_line(EntryKind::SourceLink, &link_key, 1, json!(true)),                          // 7
            names(S1, "person", 2, &["Summer", "써머"]),                                              // 8: voided by 9
            void(8),                                                                                 // 9
            subject_line(EntryKind::SubjectState, &[("subject_id", S1)], 4, json!("deleted")),      // 10
            repair,                                                                                  // 11: repair of S1's state
            subject_line(EntryKind::SubjectMember, &member_key, 2, json!(false)),                    // 12
            subject_note(S1, 1, "her note"),                                                         // 13
            note("i1", 1, "item note"),                                                              // 14: not a subject fact
            subject_line(EntryKind::SourceLink, &link_key, 2, json!(false)),                         // 15: voided by 16
            void(15),                                                                                // 16
            subject_line(EntryKind::BookMember, &[("item_id", "i1"), ("subject_id", S1)], 1, json!({"sources": [K1], "group_sources": [], "added": false})), // 17: a book, not a definition
            subject_line(EntryKind::SubjectInfo, &[("subject_id", "33333333-4444-4555-8666-777777777777")], 1, json!({"kind": "brand", "begin_date": null})), // 18: voided by 19
            void(18),                                                                                // 19
        ]);
        let mut folder = SubjectFolder::default();
        all.iter().for_each(|l| folder.push(l));
        assert_eq!(folder.unknown_kind_lines(), 0);
        let defs = folder.finish();
        assert_eq!(defs.subjects.keys().collect::<Vec<_>>(), [G1, S1], "sorted; the brand's only line is voided");
        let s1 = &defs.subjects[S1];
        assert_eq!(s1.subject_kind.as_deref(), Some("person"));
        assert_eq!(s1.names.as_ref().map(|v| (v.seq, v.after.clone())), Some((1, json!([{"name": "Summer", "match": true}]))), "the void brings back seq 1");
        assert_eq!(s1.info.as_ref().map(|v| v.after.clone()), Some(json!({"kind": "person", "begin_date": "2004"})));
        assert_eq!(s1.state.as_ref().map(|v| (v.seq, v.after.clone())), Some((11, json!("active"))), "the repair line is the state");
        assert_eq!(defs.subjects[G1].subject_kind.as_deref(), Some("group"));
        let member = &defs.members[&format!("{G1}.{S1}")];
        assert_eq!((member.group_id.as_str(), member.person_id.as_str()), (G1, S1));
        assert_eq!(member.linked.as_ref().map(|v| (v.seq, v.after.clone())), Some((12, json!(false))));
        let source = &defs.sources[K1];
        assert_eq!((source.service.as_deref(), source.profile_link.as_deref()), (Some("youtube"), Some("youtube:@odd_youth/shorts")));
        assert_eq!(source.def.as_ref().unwrap().after["label"], json!("ODD YOUTH"));
        let link = &defs.source_links[&format!("{G1}.{K1}")];
        assert_eq!((link.subject_id.as_str(), link.source_key.as_str()), (G1, K1));
        assert_eq!(link.linked.as_ref().map(|v| (v.seq, v.after.clone())), Some((7, json!(true))), "the void brings back seq 7");
        assert_eq!(defs.subject_notes[S1].after, json!("her note"));
        assert_eq!(defs.subject_notes.len(), 1);
        // the definitions agree with journal::fold per subject
        let folded = fold(&all);
        let get = |kind: EntryKind, subject: &str| folded.get(&(kind, subject.to_owned(), kind.field().unwrap().to_owned()));
        assert_eq!(s1.names.as_ref(), get(EntryKind::SubjectNames, S1));
        assert_eq!(s1.state.as_ref(), get(EntryKind::SubjectState, S1));
        assert_eq!(member.linked.as_ref(), get(EntryKind::SubjectMember, &format!("{G1}.{S1}")));
        assert_eq!(source.def.as_ref(), get(EntryKind::SourceDef, K1));
        assert_eq!(link.linked.as_ref(), get(EntryKind::SourceLink, &format!("{G1}.{K1}")));
        assert_eq!(Some(&defs.subject_notes[S1]), get(EntryKind::NoteText, &format!("subject:{S1}")));
        // pushing the voids last gives the same
        let mut reordered = SubjectFolder::default();
        all.iter().filter(|l| l.kind != EntryKind::Void).for_each(|l| reordered.push(l));
        all.iter().filter(|l| l.kind == EntryKind::Void).for_each(|l| reordered.push(l));
        assert_eq!(serde_json::to_value(reordered.finish()).unwrap(), serde_json::to_value(&defs).unwrap());
        // the tag definition folder sees nothing here
        let mut tags = DefinitionFolder::default();
        all.iter().for_each(|l| tags.push(l));
        assert!(tags.finish().is_empty());
        assert!(SubjectFolder::default().finish().subjects.is_empty());
    }

    #[test]
    fn wp0361_subject_notes_not_items() {
        // a journal holding item notes and subject notes folds each into its own subject
        let mut repair = subject_note(S1, 3, "repaired note");
        repair.kind = EntryKind::Repair;
        let all = lines(vec![
            note("i1", 1, "item one"),        // 1
            subject_note(S1, 1, "first"),     // 2
            note("i1", 2, "item one again"),  // 3
            subject_note(G1, 1, "group note"), // 4
            repair,                           // 5: repair of S1's note
        ]);
        let mut items = ItemFolder::default();
        let mut subjects = SubjectFolder::default();
        for l in &all {
            items.push(l);
            subjects.push(l);
        }
        let items = items.finish();
        assert_eq!(items.keys().collect::<Vec<_>>(), ["i1"], "subject notes are never items");
        assert_eq!(items["i1"].values[&EntryKind::NoteText].after, json!("item one again"));
        let defs = subjects.finish();
        assert_eq!(defs.subject_notes.keys().collect::<Vec<_>>(), [G1, S1]);
        assert_eq!(defs.subject_notes[S1].after, json!("repaired note"));
        assert_eq!(defs.subject_notes[G1].after, json!("group note"));
        let folded = fold(&all);
        assert_eq!(folded[&(EntryKind::NoteText, "i1".to_owned(), "text".to_owned())].after, json!("item one again"));
        assert_eq!(folded[&(EntryKind::NoteText, format!("subject:{S1}"), "text".to_owned())].after, json!("repaired note"));
        assert!(!folded.keys().any(|(_, subject, _)| subject == S1), "a subject note never folds under the bare id");
    }

    #[test]
    fn wp0361_unknown_kind_skipped_and_counted() {
        let mut later = names(S1, "person", 1, &["Summer"]);
        later.kind = EntryKind::from_wire("future.kind");
        later.field = "future_kind".into();
        let mut later_item = note("i1", 3, "");
        later_item.kind = EntryKind::from_wire("item.colour");
        later_item.field = "colour".into();
        later_item.after = json!("red");
        let mut unknown_repair = note("i1", 4, "");
        unknown_repair.kind = EntryKind::Repair;
        unknown_repair.field = "colour".into();
        let all = lines(vec![
            names(S1, "person", 1, &["Summer"]), // 1
            later,                               // 2: unknown
            note("i1", 1, "text"),               // 3
            later_item,                          // 4: unknown, with an item id
            unknown_repair,                      // 5: a repair of a field no kind owns
        ]);
        // the line round-trips through encode and decode with its unknown wire name
        assert_eq!(all[1].kind.as_str(), "future.kind");
        assert!(all[1].kind.is_unknown());
        assert_eq!(unknown_kind_lines(&all), 2);
        let mut items = ItemFolder::default();
        let mut subjects = SubjectFolder::default();
        let mut tags = DefinitionFolder::default();
        for l in &all {
            items.push(l);
            subjects.push(l);
            tags.push(l);
        }
        assert_eq!((items.unknown_kind_lines(), subjects.unknown_kind_lines()), (2, 2));
        let items = items.finish();
        assert_eq!(items["i1"].values.keys().collect::<Vec<_>>(), [&EntryKind::NoteText]);
        assert_eq!(subjects.finish().subjects.len(), 1);
        assert!(tags.finish().is_empty());
        let folded = fold(&all);
        assert_eq!(folded.len(), 2, "fold skips unknown kinds and the orphan repair");
        assert!(folded.keys().all(|(kind, _, _)| !kind.is_unknown()));
    }
}
