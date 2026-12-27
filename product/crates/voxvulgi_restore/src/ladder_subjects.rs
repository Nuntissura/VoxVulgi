//! Subjects of a safety copy (WP-0361 lead decision restore, VV-0361-TD-027): the folded
//! `SubjectDefinitions` and item books converted to `voxvulgi_subjects`' plain inputs, the subject
//! mapping (by id, else by kind and unique display fold, else made with the source id; reads only,
//! so a preview maps as the run does) and the write chunks in the decided order: subjects, then
//! sources, members and source links, then book rows and subject notes. Each chunk reads this
//! profile's rows fresh and plans with the fill rule; nothing touches a subscription.

use std::collections::{BTreeMap, BTreeSet};

use voxvulgi_annotations::{PlanOutcome, RestoreTally, SaveContext};
use voxvulgi_journal::{FoldValue, SubjectDefinitions};
use voxvulgi_kernel::{EntryKind, SbError, StorePort};
use voxvulgi_subjects::restore::{
    map_subjects, plan_restore_books, plan_restore_links, plan_restore_members, plan_restore_sources, plan_restore_subject_notes,
    plan_restore_subjects, RestoreSourceFields, RestoreSubjectFields, SubjectMapping,
};
use voxvulgi_subjects::rows::{book_key, book_rows_by_key, link_key_of, link_rows, member_key, member_rows, source_rows, subject_rows_by_key};
use voxvulgi_subjects::{BookBasis, LinkAdded, SourceRow};

use crate::ladder::read_identities;
use crate::report::{RestoreReport, SUBJECT_NOTES};

/// Subjects per chunk (three lines each), and other records per chunk.
const SUBJECTS_PER_CHUNK: usize = 60;
const BOOKS_PER_CHUNK: usize = 100;
const NOTES_PER_CHUNK: usize = 20;
const PER_CHUNK: usize = 200;

/// One book row to restore: this profile's item and mapped subject, the latest basis and hide.
#[derive(Debug, Clone, Default)]
pub(crate) struct BookWant {
    pub basis: Option<FoldValue>,
    pub hidden: Option<FoldValue>,
}

impl BookWant {
    pub(crate) fn kinds(&self) -> Vec<&'static str> {
        [(EntryKind::BookMember, self.basis.is_some()), (EntryKind::BookHidden, self.hidden.is_some())]
            .into_iter().filter(|(_, present)| *present).map(|(kind, _)| kind.as_str()).collect()
    }
}

/// The source subjects of a copy as `voxvulgi_subjects` takes them.
pub(crate) fn subject_fields(defs: &SubjectDefinitions) -> Vec<RestoreSubjectFields> {
    defs.subjects.values().map(|f| RestoreSubjectFields {
        subject_id: f.subject_id.clone(),
        subject_kind: f.subject_kind.clone(),
        names: f.names.as_ref().map(|v| v.after.clone()),
        info: f.info.as_ref().map(|v| v.after.clone()),
        state: f.state.as_ref().and_then(|v| v.after.as_str().map(str::to_owned)),
    }).collect()
}

/// Maps every source subject of the copy (reads only).
pub(crate) fn map(port: &dyn StorePort, defs: &SubjectDefinitions) -> Result<SubjectMapping, SbError> {
    if defs.subjects.is_empty() {
        return Ok(SubjectMapping::default());
    }
    map_subjects(port, &subject_fields(defs))
}

/// The in-copy counts of the subject kinds and subject notes (books are counted per item).
pub(crate) fn count_in_copy(defs: &SubjectDefinitions, report: &mut RestoreReport) {
    for f in defs.subjects.values() {
        for (kind, present) in [(EntryKind::SubjectNames, f.names.is_some()), (EntryKind::SubjectInfo, f.info.is_some()), (EntryKind::SubjectState, f.state.is_some())] {
            report.kind(kind.as_str()).in_copy += u64::from(present);
        }
    }
    report.kind(EntryKind::SubjectMember.as_str()).in_copy += defs.members.values().filter(|m| m.linked.is_some()).count() as u64;
    report.kind(EntryKind::SourceDef.as_str()).in_copy += defs.sources.values().filter(|s| s.def.is_some()).count() as u64;
    report.kind(EntryKind::SourceLink.as_str()).in_copy += defs.source_links.values().filter(|l| l.linked.is_some()).count() as u64;
    report.kind(SUBJECT_NOTES).in_copy += defs.subject_notes.len() as u64;
}

/// One write chunk of subject records.
#[derive(Debug, Clone)]
pub(crate) enum SubjectChunk {
    /// Source facts with this profile's subject id and the merge target mapped.
    Subjects(Vec<RestoreSubjectFields>),
    Sources(Vec<RestoreSourceFields>),
    /// (mapped group, mapped person, linked)
    Members(Vec<(String, String, bool)>),
    /// (mapped subject, the source, linked, the added facts of `sourcebook.source.add`)
    Links(Vec<(String, SourceRow, bool, Option<LinkAdded>)>),
    /// (this profile's item, mapped subject, the wanted row)
    Books(Vec<(String, String, BookWant)>),
    /// (mapped subject, text)
    Notes(Vec<(String, String)>),
}

fn chunked<T: Clone>(list: Vec<T>, size: usize, make: fn(Vec<T>) -> SubjectChunk) -> Vec<SubjectChunk> {
    list.chunks(size).map(|c| make(c.to_vec())).collect()
}

fn latest_bool(value: &Option<FoldValue>) -> Option<bool> {
    value.as_ref().and_then(|v| v.after.as_bool())
}

/// The write chunks of the copy's subject records in the decided order. Records whose subject
/// is not defined in the copy are counted not matched.
pub(crate) fn chunks(defs: &SubjectDefinitions, mapping: &SubjectMapping, books: &BTreeMap<(String, String), BookWant>, report: &mut RestoreReport) -> Vec<SubjectChunk> {
    let mut out = Vec::new();
    let mut subjects: Vec<RestoreSubjectFields> = Vec::new();
    for mut fields in subject_fields(defs) {
        let Some(target) = mapping.target(&fields.subject_id) else { continue };
        fields.state = fields.state.map(|s| mapping.map_state(&s));
        fields.subject_id = target.to_owned();
        if !subjects.iter().any(|s| s.subject_id == fields.subject_id) {
            subjects.push(fields);
        } else {
            // A second source subject mapped by name onto the same subject: this profile keeps its own.
            for kind in [EntryKind::SubjectNames, EntryKind::SubjectInfo, EntryKind::SubjectState] {
                report.kind(kind.as_str()).kept += 1;
            }
        }
    }
    out.extend(chunked(subjects, SUBJECTS_PER_CHUNK, SubjectChunk::Subjects));
    let mut sources = Vec::new();
    for s in defs.sources.values() {
        match (&s.def, &s.service, &s.profile_link) {
            (Some(def), Some(service), Some(link)) => sources.push(RestoreSourceFields {
                source_key: s.source_key.clone(), service: service.clone(), profile_link: link.clone(), def: def.after.clone(),
            }),
            (Some(_), _, _) => report.kind(EntryKind::SourceDef.as_str()).not_matched += 1,
            _ => {}
        }
    }
    out.extend(chunked(sources, PER_CHUNK, SubjectChunk::Sources));
    let mut members = BTreeMap::new();
    for m in defs.members.values() {
        let Some(linked) = latest_bool(&m.linked) else { continue };
        match (mapping.target(&m.group_id), mapping.target(&m.person_id)) {
            (Some(g), Some(p)) => { members.entry(member_key(g, p)).or_insert((g.to_owned(), p.to_owned(), linked)); }
            _ => report.kind(EntryKind::SubjectMember.as_str()).not_matched += 1,
        }
    }
    out.extend(chunked(members.into_values().collect(), PER_CHUNK, SubjectChunk::Members));
    let mut links = BTreeMap::new();
    for l in defs.source_links.values() {
        // WP-0373: the flag, or the flag with the added facts of `sourcebook.source.add`
        let Some((linked, added)) = l.linked.as_ref().and_then(|v| voxvulgi_subjects::rows::link_state(&v.after)) else { continue };
        let source = defs.sources.get(&l.source_key);
        let service = l.service.clone().or_else(|| source.and_then(|s| s.service.clone()));
        let profile_link = l.profile_link.clone().or_else(|| source.and_then(|s| s.profile_link.clone()));
        match (mapping.target(&l.subject_id), service, profile_link) {
            (Some(subject), Some(service), Some(profile_link)) => {
                let row = SourceRow {
                    source_key: l.source_key.clone(), service, profile_link, profile_id: None, label: String::new(), via: "subscription".into(),
                    state: "listed".into(), added_by: None, added_at_ms: None, added_verified: None, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
                };
                links.entry(link_key_of(subject, &l.source_key)).or_insert((subject.to_owned(), row, linked, added));
            }
            _ => report.kind(EntryKind::SourceLink.as_str()).not_matched += 1,
        }
    }
    out.extend(chunked(links.into_values().collect(), PER_CHUNK, SubjectChunk::Links));
    let book_list: Vec<(String, String, BookWant)> = books.iter().map(|((item, subject), want)| (item.clone(), subject.clone(), want.clone())).collect();
    out.extend(chunked(book_list, BOOKS_PER_CHUNK, SubjectChunk::Books));
    let mut notes = BTreeMap::new();
    for (source_id, value) in &defs.subject_notes {
        match (mapping.target(source_id), value.after.as_str()) {
            (Some(subject), Some(text)) => { notes.entry(subject.to_owned()).or_insert_with(|| text.to_owned()); }
            _ => report.kind(SUBJECT_NOTES).not_matched += 1,
        }
    }
    out.extend(chunked(notes.into_iter().collect(), NOTES_PER_CHUNK, SubjectChunk::Notes));
    out
}

/// A tally whose `note.text` counts are subject notes (the report row `note.text (subjects)`).
fn as_subject_notes(mut tally: RestoreTally) -> RestoreTally {
    for map in [&mut tally.written, &mut tally.already, &mut tally.kept] {
        if let Some(n) = map.remove(EntryKind::NoteText.as_str()) {
            map.insert(SUBJECT_NOTES.to_owned(), n);
        }
    }
    tally
}

impl SubjectChunk {
    pub(crate) fn len(&self) -> usize {
        match self {
            SubjectChunk::Subjects(v) => v.len(),
            SubjectChunk::Sources(v) => v.len(),
            SubjectChunk::Members(v) => v.len(),
            SubjectChunk::Links(v) => v.len(),
            SubjectChunk::Books(v) => v.len(),
            SubjectChunk::Notes(v) => v.len(),
        }
    }

    pub(crate) fn split(self) -> (Self, Self) {
        fn halves<T>(mut v: Vec<T>, make: fn(Vec<T>) -> SubjectChunk) -> (SubjectChunk, SubjectChunk) {
            let rest = v.split_off(v.len() / 2);
            (make(v), make(rest))
        }
        match self {
            SubjectChunk::Subjects(v) => halves(v, SubjectChunk::Subjects),
            SubjectChunk::Sources(v) => halves(v, SubjectChunk::Sources),
            SubjectChunk::Members(v) => halves(v, SubjectChunk::Members),
            SubjectChunk::Links(v) => halves(v, SubjectChunk::Links),
            SubjectChunk::Books(v) => halves(v, SubjectChunk::Books),
            SubjectChunk::Notes(v) => halves(v, SubjectChunk::Notes),
        }
    }

    /// The kinds a book of an item that went away loses with this chunk.
    pub(crate) fn gone_kinds(&self, item: &str) -> Vec<&'static str> {
        match self {
            SubjectChunk::Books(v) => v.iter().filter(|(i, _, _)| i == item).flat_map(|(_, _, w)| w.kinds()).collect(),
            _ => Vec::new(),
        }
    }

    /// Fresh reads of this profile's rows, then the fill-rule planner: (plan, tally, items gone).
    pub(crate) fn plan(&self, port: &dyn StorePort, ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally, Vec<String>), SbError> {
        let nothing = || (PlanOutcome::NothingToDo(serde_json::Value::Null), RestoreTally::default());
        let (plan, tally, gone) = match self {
            SubjectChunk::Subjects(v) => {
                let mut rows: BTreeMap<String, _> = subject_rows_by_key(port, &v.iter().map(|s| s.subject_id.clone()).collect::<Vec<_>>())?
                    .into_iter().map(|r| (r.subject_id.clone(), r)).collect();
                let items: Vec<_> = v.iter().map(|s| (rows.remove(&s.subject_id), s.clone())).collect();
                let (p, t) = plan_restore_subjects(&items, ctx)?;
                (p, t, Vec::new())
            }
            SubjectChunk::Sources(v) => {
                let mut rows: BTreeMap<String, _> = source_rows(port, &v.iter().map(|s| s.source_key.clone()).collect::<Vec<_>>())?
                    .into_iter().map(|r| (r.source_key.clone(), r)).collect();
                let items: Vec<_> = v.iter().map(|s| (rows.remove(&s.source_key), s.clone())).collect();
                let (p, t) = plan_restore_sources(&items, ctx)?;
                (p, t, Vec::new())
            }
            SubjectChunk::Members(v) => {
                let mut rows: BTreeMap<String, _> = member_rows(port, &v.iter().map(|(g, p, _)| member_key(g, p)).collect::<Vec<_>>())?
                    .into_iter().map(|r| (member_key(&r.group_id, &r.person_id), r)).collect();
                let items: Vec<_> = v.iter().map(|(g, p, l)| (rows.remove(&member_key(g, p)), g.clone(), p.clone(), *l)).collect();
                let (p, t) = plan_restore_members(&items, ctx)?;
                (p, t, Vec::new())
            }
            SubjectChunk::Links(v) => {
                let keys: Vec<String> = v.iter().map(|(s, src, ..)| link_key_of(s, &src.source_key)).collect();
                let mut rows: BTreeMap<String, _> = link_rows(port, &keys)?.into_iter().map(|r| (link_key_of(&r.subject_id, &r.source_key), r)).collect();
                let items: Vec<_> = v.iter().map(|(s, src, l, a)| (rows.remove(&link_key_of(s, &src.source_key)), s.clone(), src.clone(), *l, a.clone())).collect();
                let (p, t) = plan_restore_links(&items, ctx)?;
                (p, t, Vec::new())
            }
            SubjectChunk::Books(v) => {
                let ids: Vec<String> = v.iter().map(|(i, _, _)| i.clone()).collect::<BTreeSet<_>>().into_iter().collect();
                let found = read_identities(port, &ids)?;
                let gone: Vec<String> = ids.iter().filter(|id| !found.contains_key(*id)).cloned().collect();
                let keys: Vec<String> = v.iter().map(|(i, s, _)| book_key(s, i)).collect();
                let mut rows: BTreeMap<String, _> = book_rows_by_key(port, &keys)?.into_iter().map(|r| (book_key(&r.subject_id, &r.item_id), r)).collect();
                let items: Vec<_> = v.iter().filter_map(|(i, s, w)| found.get(i).map(|(identity, _)| (identity.clone(), rows.remove(&book_key(s, i)), s.clone(),
                    w.basis.as_ref().and_then(|b| BookBasis::from_value(&b.after)), latest_bool(&w.hidden)))).collect();
                if items.is_empty() {
                    let (p, t) = nothing();
                    return Ok((p, t, gone));
                }
                let (p, t) = plan_restore_books(&items, ctx)?;
                (p, t, gone)
            }
            SubjectChunk::Notes(v) => {
                let items: Vec<_> = v.iter().map(|(s, text)| Ok((s.clone(), voxvulgi_subjects::reads::subject_note(port, s)?, text.clone()))).collect::<Result<_, SbError>>()?;
                let (p, t) = plan_restore_subject_notes(&items, ctx)?;
                (p, t, Vec::new())
            }
        };
        let tally = if matches!(self, SubjectChunk::Notes(_)) { as_subject_notes(tally) } else { tally };
        Ok((plan, tally, gone))
    }
}

/// Book rows of a would-be registration in a preview: no rows yet, so a basis in the book (or a
/// hide) is restored, anything else is already so (the run's fill rule on an empty item).
pub(crate) fn count_pending_books(want: &BookWant, report: &mut RestoreReport) {
    let in_book = want.basis.as_ref().and_then(|b| BookBasis::from_value(&b.after)).is_some_and(|b| b.in_book());
    let hidden = latest_bool(&want.hidden).unwrap_or(false);
    if !in_book && !hidden {
        report.kind(EntryKind::BookMember.as_str()).already += 1;
        return;
    }
    report.kind(EntryKind::BookMember.as_str()).restored += 1;
    if hidden {
        report.kind(EntryKind::BookHidden.as_str()).restored += 1;
    }
}
