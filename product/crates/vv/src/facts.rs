//! The facts of a safety copy, read with the same read-only reader and item fold as restore
//! (VV-0364-TD-009, TD-010), and the neutral facts file of `vv rebuild` (VV-0364-TD-027).
//! WP-0360 (VV-0360-TD-024): tag definitions (`tag.name`, `tag.state`) fold per tag id with the
//! journal crate's `DefinitionFolder`; links (`tag.link`, `tag.pos`) per item and tag. The facts
//! file's header gains `tags` and each item line `links` when the copy holds any, so the files of
//! copies without tag lines are byte-identical to those of WP-0364.
//! WP-0361 (VV-0361-TD-029): subjects, members, sources and source links fold with the journal
//! crate's `SubjectFolder`, books per item with `ItemFolder`; the header gains `subjects`,
//! `members`, `sources` and `source_links` and each item line `books` when the copy holds any, so
//! the files of earlier copies stay byte-identical; lines of an unknown kind are skipped and counted.
//! WP-0365 (VV-0365-TD-031): captures and batches of old jobs brought in fold with the journal
//! crate's `AdoptFolder`; the header gains `batches` and one `{capture}` line per capture follows the
//! item lines when the copy holds any, so the files of earlier copies stay byte-identical.
//! WP-0362 (VV-0362-TD-039): the eight calendar kinds fold with the journal crate's
//! `CalendarFolder`; the header gains `imports`, `events` and `vault_links` and one `{placement}`
//! and `{attachment}` line each follows the captures when the copy holds any; `event.place` values
//! the item fold also sees are left out of the items (placements have their own lines).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;
use voxvulgi_journal::{
    check_source, encode_canonical, fold_source, AdoptDefinitions, AdoptFolder, CalendarFolder, DefinitionFolder, FoldValue, FoldedCalendar, ItemFacts, ItemFolder, JournalError,
    SourceSummary, SubjectDefinitions, SubjectFolder, TagFacts,
};
use voxvulgi_kernel::EntryKind;

/// Facts of the good lines (seq 1 to `summary.last_good_seq`).
pub struct Facts {
    pub summary: SourceSummary,
    pub items: BTreeMap<String, ItemFacts>,
    /// WP-0360: tag and album definitions per tag id.
    pub tags: BTreeMap<String, TagFacts>,
    /// WP-0361: subjects, members, sources, source links and subject notes.
    pub subjects: SubjectDefinitions,
    /// WP-0361: good lines of a kind this build does not know (skipped).
    pub unknown_kind_lines: u64,
    /// WP-0365: captures and batches of old jobs brought in.
    pub adopt: AdoptDefinitions,
    /// WP-0362: events, placements, attachments, old-job event imports and notes matches.
    pub calendar: FoldedCalendar,
    at_ms: BTreeMap<u64, i64>,
}

/// Pass 1 and pass 2 over `dir` (read only).
pub fn read_facts(dir: &Path) -> Result<Facts, JournalError> {
    let summary = check_source(dir, u64::MAX)?;
    let mut folder = ItemFolder::default();
    let mut definitions = DefinitionFolder::default();
    let mut subjects = SubjectFolder::default();
    let mut adopt = AdoptFolder::default();
    let mut calendar = CalendarFolder::default();
    let mut at_ms = BTreeMap::new();
    fold_source(dir, &summary, &mut |line| {
        at_ms.insert(line.seq, line.at_ms);
        folder.push(line);
        definitions.push(line);
        subjects.push(line);
        adopt.push(line);
        calendar.push(line);
    })?;
    let unknown_kind_lines = folder.unknown_kind_lines();
    let mut items = folder.finish();
    for facts in items.values_mut() {
        facts.values.remove(&EntryKind::EventPlace);
    }
    items.retain(|_, f| !f.values.is_empty() || !f.links.is_empty() || !f.books.is_empty());
    Ok(Facts { summary, items, tags: definitions.finish(), subjects: subjects.finish(), unknown_kind_lines, adopt: adopt.finish(), calendar: calendar.finish(), at_ms })
}

impl Facts {
    /// Folded facts per kind wire name: items with a value of that kind; for `tag.link` and
    /// `tag.pos` the (item, tag) pairs with that fact; for `tag.name` and `tag.state` the tags
    /// with that fact (the in-app restore preview's "in the copy" counts).
    pub fn facts_per_kind(&self) -> BTreeMap<String, u64> {
        let mut out: BTreeMap<String, u64> = BTreeMap::new();
        let mut count = |kind: &str| *out.entry(kind.to_owned()).or_default() += 1;
        for facts in self.items.values() {
            for kind in facts.values.keys() {
                count(kind.as_str());
            }
            for link in facts.links.values() {
                if link.linked.is_some() {
                    count("tag.link");
                }
                if link.pos.is_some() {
                    count("tag.pos");
                }
            }
        }
        for tag in self.tags.values() {
            if tag.name.is_some() {
                count("tag.name");
            }
            if tag.state.is_some() {
                count("tag.state");
            }
        }
        // WP-0361: books per (item, subject); subjects, members, sources and links per record;
        // subject notes per subject under "note.text (subjects)"
        for facts in self.items.values() {
            for book in facts.books.values() {
                if book.basis.is_some() {
                    count("book.member");
                }
                if book.hidden.is_some() {
                    count("book.hidden");
                }
            }
        }
        let s = &self.subjects;
        for subject in s.subjects.values() {
            for (fact, kind) in [(&subject.names, "subject.names"), (&subject.info, "subject.info"), (&subject.state, "subject.state")] {
                if fact.is_some() {
                    count(kind);
                }
            }
        }
        for _ in s.members.values().filter(|m| m.linked.is_some()) {
            count("subject.member");
        }
        for _ in s.sources.values().filter(|f| f.def.is_some()) {
            count("source.def");
        }
        for _ in s.source_links.values().filter(|l| l.linked.is_some()) {
            count("source.link");
        }
        for _ in s.subject_notes.values() {
            count("note.text (subjects)");
        }
        self.adopt.captures.values().filter(|c| c.value.is_some()).for_each(|_| count("capture.def"));
        self.adopt.batches.values().filter(|b| b.value.is_some()).for_each(|_| count("batch.def"));
        let c = &self.calendar;
        for e in c.events.values() {
            for (fact, kind) in [(&e.def, "event.def"), (&e.origin, "event.origin"), (&e.confirm, "event.confirm"), (&e.state, "event.state")] {
                if fact.is_some() {
                    count(kind);
                }
            }
        }
        c.placements.values().for_each(|_| count("event.place"));
        c.attachments.values().for_each(|_| count("event.attach"));
        c.imports.values().for_each(|_| count("calendar.import"));
        c.vault_links.values().for_each(|_| count("vault.link"));
        out
    }

    /// WP-0362: the header's `imports`, `events` and `vault_links` and the `{placement}` and
    /// `{attachment}` lines (each record its after values with its ids, `seq` and `at_ms`).
    pub fn calendar_lists(&self) -> (Vec<(&'static str, Value)>, Vec<Value>) {
        let c = &self.calendar;
        let events: Vec<Value> = c.events.values().map(|e| {
            let part = |v: &Option<FoldValue>| self.adopt_record(&[], v);
            json!({"event_id": e.event_id, "def": part(&e.def), "origin": part(&e.origin), "confirm": part(&e.confirm), "state": part(&e.state)})
        }).collect();
        let imports: Vec<Value> = c.imports.values().map(|i| self.adopt_record(&[("import_id", &i.import_id)], &i.value)).collect();
        let links: Vec<Value> = c.vault_links.values().map(|l| self.adopt_record(&[("vault_id", &l.vault_id)], &l.value)).collect();
        let header = [("imports", imports), ("events", events), ("vault_links", links)].into_iter().filter(|(_, l)| !l.is_empty()).map(|(n, l)| (n, Value::Array(l))).collect();
        let mut lines: Vec<Value> = c.placements.values().map(|p| {
            let id = &p.identity;
            let mut record = self.adopt_record(&[("event_id", &p.event_id), ("item_id", &id.item_id)], &p.value);
            record["identity"] = json!({"hash": id.hash, "service": id.service, "media_id": id.media_id, "media_path": id.media_path, "item_id": id.item_id});
            json!({"placement": record})
        }).collect();
        lines.extend(c.attachments.values().map(|a| json!({"attachment": self.adopt_record(&[("attachment_id", &a.attachment_id), ("event_id", &a.event_id)], &a.value)})));
        (header, lines)
    }

    fn at(&self, value: &FoldValue) -> i64 {
        self.at_ms.get(&value.seq).copied().unwrap_or(0)
    }

    /// One item as `{identity {hash, service, media_id, media_path, item_id}, facts {<kind>: {after,
    /// seq, at_ms}}}`, plus `links {<tag_id>: {linked, pos, seq, at_ms}}` when it has any (`seq` and
    /// `at_ms` of the later of its two facts; an absent fact is null).
    pub fn item_value(&self, facts: &ItemFacts) -> Value {
        let id = &facts.identity;
        let mut by_kind = Map::new();
        for (kind, value) in &facts.values {
            by_kind.insert(kind.as_str().to_owned(), json!({"after": value.after, "seq": value.seq, "at_ms": self.at(value)}));
        }
        let mut item = json!({
            "identity": {"hash": id.hash, "service": id.service, "media_id": id.media_id, "media_path": id.media_path, "item_id": id.item_id},
            "facts": by_kind,
        });
        if !facts.links.is_empty() {
            let mut links = Map::new();
            for (tag_id, link) in &facts.links {
                let latest = [&link.linked, &link.pos].into_iter().flatten().max_by_key(|v| v.seq);
                links.insert(
                    tag_id.clone(),
                    json!({
                        "linked": link.linked.as_ref().map(|v| v.after.clone()),
                        "pos": link.pos.as_ref().map(|v| v.after.clone()),
                        "seq": latest.map(|v| v.seq),
                        "at_ms": latest.map(|v| self.at(v)),
                    }),
                );
            }
            item["links"] = Value::Object(links);
        }
        if !facts.books.is_empty() {
            let mut books = Map::new();
            for (subject_id, book) in &facts.books {
                let latest = [&book.basis, &book.hidden].into_iter().flatten().max_by_key(|v| v.seq);
                books.insert(
                    subject_id.clone(),
                    json!({
                        "basis": book.basis.as_ref().map(|v| v.after.clone()),
                        "hidden": book.hidden.as_ref().map(|v| v.after.clone()),
                        "seq": latest.map(|v| v.seq),
                        "at_ms": latest.map(|v| self.at(v)),
                    }),
                );
            }
            item["books"] = Value::Object(books);
        }
        item
    }

    /// WP-0361: the header's `subjects` (`[{subject_id, kind, names, begin_date, state, note}]`),
    /// `members` (`[{group_id, person_id, linked}]`), `sources` (`[{source_key, service,
    /// profile_link, profile_id, label}]`) and `source_links` (`[{subject_id, source_key, linked}]`),
    /// each sorted by its key; a list the copy holds nothing for is left out. WP-0373: a source and
    /// a link added by `sourcebook.source.add` also carry their added facts (`via`, `added_by`,
    /// `added_at_ms`, `added_verified`, and for a link `note` and `listing`).
    pub fn subject_lists(&self) -> Vec<(&'static str, Value)> {
        let s = &self.subjects;
        let after = |v: &Option<FoldValue>| v.as_ref().map(|v| v.after.clone());
        let subjects: Vec<Value> = s
            .subjects
            .values()
            .map(|f| {
                let info = after(&f.info);
                let kind = info.as_ref().and_then(|i| i.get("kind").cloned()).unwrap_or_else(|| json!(f.subject_kind));
                json!({
                    "subject_id": f.subject_id,
                    "kind": kind,
                    "names": after(&f.names),
                    "begin_date": info.as_ref().and_then(|i| i.get("begin_date").cloned()).unwrap_or(Value::Null),
                    "state": after(&f.state),
                    "note": s.subject_notes.get(&f.subject_id).map(|v| v.after.clone()),
                })
            })
            .collect();
        let members: Vec<Value> = s.members.values().map(|m| json!({"group_id": m.group_id, "person_id": m.person_id, "linked": after(&m.linked)})).collect();
        let sources: Vec<Value> = s
            .sources
            .values()
            .map(|f| {
                let def = after(&f.def).unwrap_or(Value::Null);
                let mut source = json!({"source_key": f.source_key, "service": f.service, "profile_link": f.profile_link, "profile_id": def.get("profile_id").cloned().unwrap_or(Value::Null), "label": def.get("label").cloned().unwrap_or(Value::Null)});
                if def.get("added_by").is_some_and(|by| !by.is_null()) {
                    for field in ["via", "added_by", "added_at_ms", "added_verified"] {
                        source[field] = def.get(field).cloned().unwrap_or(Value::Null);
                    }
                }
                source
            })
            .collect();
        let links: Vec<Value> = s
            .source_links
            .values()
            .map(|l| match after(&l.linked) {
                // the flag with the added facts: the flag stays `linked`, the facts ride beside it
                Some(Value::Object(mut facts)) => {
                    facts.insert("subject_id".into(), json!(l.subject_id));
                    facts.insert("source_key".into(), json!(l.source_key));
                    Value::Object(facts)
                }
                linked => json!({"subject_id": l.subject_id, "source_key": l.source_key, "linked": linked}),
            })
            .collect();
        [("subjects", subjects), ("members", members), ("sources", sources), ("source_links", links)]
            .into_iter()
            .filter(|(_, list)| !list.is_empty())
            .map(|(name, list)| (name, Value::Array(list)))
            .collect()
    }

    /// WP-0365: one record's after value with its ids, `seq` and `at_ms` added.
    fn adopt_record(&self, ids: &[(&str, &str)], value: &Option<FoldValue>) -> Value {
        let mut out = value.as_ref().map(|v| v.after.clone()).filter(Value::is_object).unwrap_or_else(|| json!({}));
        for (k, v) in ids {
            out[*k] = json!(v);
        }
        out["seq"] = json!(value.as_ref().map(|v| v.seq));
        out["at_ms"] = json!(value.as_ref().map(|v| self.at(v)));
        out
    }

    /// WP-0365: the header's `batches`: `[{batch_id, label, format, root_display, store_root, lists,
    /// state, runs, started_at_ms, finished_at_ms, seq, at_ms}]` sorted by batch id.
    pub fn batches_value(&self) -> Value {
        Value::Array(self.adopt.batches.values().map(|b| self.adopt_record(&[("batch_id", &b.batch_id)], &b.value)).collect())
    }

    /// WP-0365: the captures as `{capture: {capture_id, batch_id, scrape_id, <after>, seq, at_ms}}`,
    /// sorted by capture id; `scrape_id` keeps only the captures of that picture.
    pub fn capture_values(&self, scrape_id: Option<&str>) -> Vec<Value> {
        self.adopt
            .captures
            .values()
            .filter(|c| scrape_id.is_none_or(|s| c.scrape_id.eq_ignore_ascii_case(s)))
            .map(|c| json!({"capture": self.adopt_record(&[("capture_id", &c.capture_id), ("batch_id", &c.batch_id), ("scrape_id", &c.scrape_id)], &c.value)}))
            .collect()
    }

    /// The tags of the header: `[{tag_id, kind, name, state}]` sorted by tag id.
    pub fn tags_value(&self) -> Value {
        Value::Array(
            self.tags
                .values()
                .map(|t| {
                    json!({
                        "tag_id": t.tag_id,
                        "kind": t.kind,
                        "name": t.name.as_ref().map(|v| v.after.clone()),
                        "state": t.state.as_ref().map(|v| v.after.clone()),
                    })
                })
                .collect(),
        )
    }

    /// The facts file: a header line `{v, kind: "vv.facts", head_sha, last_seq, partial, items}`
    /// (plus `tags` when the copy holds tag definitions, and `subjects`, `members`, `sources`,
    /// `source_links` when it holds subject facts),
    /// then one line per item sorted by item id, each RFC 8785 bytes plus `\n`.
    pub fn file_bytes(&self) -> Result<Vec<u8>, JournalError> {
        let header = json!({
            "v": 1,
            "kind": "vv.facts",
            "head_sha": self.summary.head_sha,
            "last_seq": self.summary.last_good_seq,
            "partial": self.summary.damage.is_some(),
            "items": self.items.len(),
        });
        let mut header = header;
        if !self.tags.is_empty() {
            header["tags"] = self.tags_value();
        }
        for (name, list) in self.subject_lists() {
            header[name] = list;
        }
        if !self.adopt.batches.is_empty() {
            header["batches"] = self.batches_value();
        }
        let (calendar_header, calendar_lines) = self.calendar_lists();
        for (name, list) in calendar_header {
            header[name] = list;
        }
        let mut out = encode_canonical(&header)?;
        out.push(b'\n');
        for facts in self.items.values() {
            out.extend(encode_canonical(&self.item_value(facts))?);
            out.push(b'\n');
        }
        for line in self.capture_values(None).into_iter().chain(calendar_lines) {
            out.extend(encode_canonical(&line)?);
            out.push(b'\n');
        }
        Ok(out)
    }
}
