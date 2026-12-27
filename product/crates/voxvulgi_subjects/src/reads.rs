//! Reads of the packet-5 records (VV-0361-TD-005 to TD-014, TD-031): the subject list, members,
//! groups, links, sources, book rows, who marks and book counts, and the limit checks callers run
//! before planning. Every read goes through an index or record keys.

use crate::names::{fold_titles, SubjectName};
use crate::rows::{
    book_key, book_rows_by_key, link_key_of, link_rows, member_key, member_rows, read_keyed, source_rows, subject_rows_by_key, BookRow, MemberRow,
    SourceLinkRow, SourceRow, SubjectRow, BOOK_COLS, LINK_COLS, MEMBER_COLS, SUBJECT_COLS,
};
use crate::schema::{SubjectKind, IN_BATCH, MAX_ACTIVE_SUBJECTS, MAX_LISTINGS, MAX_MEMBERS, MAX_SOURCES};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use voxvulgi_annotations::{subject_note_key, NoteRow};
use voxvulgi_kernel::store_ext::{read_at, read_last};
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};

/// Every subject row (the list is built for dozens, at most 1,000 active).
pub fn all_subjects_sql() -> String {
    format!("SELECT {SUBJECT_COLS} FROM sb_subject WHERE subject_id != NONE;")
}
/// Linked member rows of every group.
pub const LINKED_MEMBERS_SQL: &str = "SELECT VALUE [group_id, person_id] FROM sb_member WHERE linked = true;";
/// Linked source links of every subject that count (WP-0373, VV-0373-TD-003: not the listings
/// of `sourcebook.source.add`).
pub const LINKED_LINKS_SQL: &str = "SELECT VALUE [subject_id, source_key] FROM sb_source_link WHERE linked = true AND listing != true;";
/// The linked listings of every subject (WP-0373).
pub const LISTING_LINKS_SQL: &str = "SELECT VALUE [subject_id, source_key] FROM sb_source_link WHERE linked = true AND listing = true;";

pub fn members_of_sql() -> String {
    format!("SELECT {MEMBER_COLS} FROM sb_member WHERE group_id = $g;")
}
pub fn groups_of_sql() -> String {
    format!("SELECT {MEMBER_COLS} FROM sb_member WHERE person_id = $p;")
}
pub fn links_of_sql() -> String {
    format!("SELECT {LINK_COLS} FROM sb_source_link WHERE subject_id = $s;")
}
pub fn links_of_source_sql() -> String {
    format!("SELECT {LINK_COLS} FROM sb_source_link WHERE source_key = $k;")
}
/// WP-0372 (VV-0372-TD-005): `$fold_g` guarded finds a fold stored as text, `$fold` as computed one
/// stored typed before WP-0372; `exact_fold` marks the text rows.
pub fn similar_sql() -> String {
    format!("SELECT {SUBJECT_COLS}, type::is_string(name_fold) AS exact_fold FROM sb_subject WHERE name_fold = string::slice($fold_g, 1) OR name_fold = $fold;")
}
/// Book rows of one subject in item order (idx_sb_book_item_subject), after `$after`.
pub fn book_rows_all_sql(after: bool, limit: usize) -> String {
    if after {
        format!("SELECT {BOOK_COLS} FROM sb_book_item WHERE subject_id = $s AND item_id > $after ORDER BY item_id ASC LIMIT {limit};")
    } else {
        format!("SELECT {BOOK_COLS} FROM sb_book_item WHERE subject_id = $s ORDER BY item_id ASC LIMIT {limit};")
    }
}
pub fn item_books_sql() -> String {
    format!("SELECT {BOOK_COLS}, added_save, added_by, added_verified FROM sb_book_item WHERE item_id = $i;")
}
/// Who marks: one statement per batch of at most 32 item ids (`$b0`, `$b1`, ...).
pub fn who_sql(batches: usize) -> String {
    (0..batches).map(|i| format!("SELECT VALUE [item_id, subject_id] FROM sb_book_item WHERE item_id IN $b{i} AND in_book = true AND hidden_in_book = false;\n")).collect()
}
/// Book counts of one subject through idx_sb_book_when: in the book and shown, hidden from the
/// book, shown without an upload date.
pub const BOOK_COUNTS_SQL: &str = "SELECT count() FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = false GROUP ALL;\n\
SELECT count() FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = true GROUP ALL;\n\
SELECT count() FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = false AND when_basis = 'download' GROUP ALL;";
/// Items in a book per subject, one statement per subject (`$s0`, `$s1`, ...).
pub fn items_count_sql(subjects: usize) -> String {
    (0..subjects).map(|i| format!("SELECT count() FROM sb_book_item WHERE subject_id = $s{i} AND in_book = true AND hidden_in_book = false GROUP ALL;\n")).collect()
}

/// One subject of the list (`sourcebook.subjects.list`).
#[derive(Debug, Clone, Serialize)]
pub struct SubjectEntry {
    pub subject_id: String,
    pub kind: SubjectKind,
    pub name: String,
    /// The list name: a person with her groups in parentheses, "Summer (ODD YOUTH)".
    pub display: String,
    pub names: Vec<SubjectName>,
    pub begin_date: Option<String>,
    /// `active`, `deleted` or `merged`.
    pub state: String,
    pub merged_into: Option<String>,
    /// Active groups a person is a linked member of.
    pub groups: Vec<String>,
    /// Active persons linked to a group.
    pub members: Vec<String>,
    /// Linked sources that count (not the listings of `sourcebook.source.add`).
    pub sources: u64,
    /// WP-0373: linked listings (`sourcebook.sources.list` serves them).
    pub sources_listed: u64,
    /// Items in the book and not hidden in it (None when counts were not asked).
    pub items: Option<u64>,
    pub rev: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BookCounts {
    pub in_book: u64,
    pub hidden_in_book: u64,
    pub undated: u64,
}

fn count_at(results: &[Value], index: usize) -> u64 {
    results.get(index).and_then(|v| v.as_array()).and_then(|a| a.first()).and_then(|r| r["count"].as_u64()).unwrap_or(0)
}

/// The subjects, sorted by display fold then id; deleted and merged ones only with
/// `include_retired`. `with_counts` adds the book item counts (one count statement per subject).
pub fn list_subjects(port: &dyn StorePort, include_retired: bool, with_counts: bool) -> Result<Vec<SubjectEntry>, SbError> {
    let rows: Vec<SubjectRow> = read_last(port, &all_subjects_sql(), json!({}))?;
    let by_id: HashMap<&str, &SubjectRow> = rows.iter().map(|r| (r.subject_id.as_str(), r)).collect();
    let pairs: Vec<(String, String)> = read_last(port, LINKED_MEMBERS_SQL, json!({}))?;
    let links: Vec<(String, String)> = read_last(port, LINKED_LINKS_SQL, json!({}))?;
    let active = |id: &str| by_id.get(id).is_some_and(|r| r.is_active());
    let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut members: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (group, person) in &pairs {
        if active(group) && active(person) {
            groups.entry(person.as_str()).or_default().push(group.clone());
            members.entry(group.as_str()).or_default().push(person.clone());
        }
    }
    let listings: Vec<(String, String)> = read_last(port, LISTING_LINKS_SQL, json!({}))?;
    let (mut sources, mut listed): (BTreeMap<&str, u64>, BTreeMap<&str, u64>) = Default::default();
    for (subject, _) in &links {
        *sources.entry(subject.as_str()).or_default() += 1;
    }
    for (subject, _) in &listings {
        *listed.entry(subject.as_str()).or_default() += 1;
    }
    let name_of = |id: &str| by_id.get(id).map(|r| (r.name_fold.clone(), r.name.clone())).unwrap_or_default();
    let mut out: Vec<SubjectEntry> = rows
        .iter()
        .filter(|r| include_retired || r.is_active())
        .map(|r| {
            let mut g = groups.get(r.subject_id.as_str()).cloned().unwrap_or_default();
            g.sort_by_key(|id| (name_of(id).0, id.clone()));
            let mut m = members.get(r.subject_id.as_str()).cloned().unwrap_or_default();
            m.sort_by_key(|id| (name_of(id).0, id.clone()));
            let display = if g.is_empty() { r.name.clone() } else { format!("{} ({})", r.name, g.iter().map(|id| name_of(id).1).collect::<Vec<_>>().join(", ")) };
            SubjectEntry {
                subject_id: r.subject_id.clone(), kind: r.kind, name: r.name.clone(), display, names: r.names.clone(), begin_date: r.begin_date.clone(),
                state: r.sb_state.clone(), merged_into: r.merged_into.clone(), groups: g, members: m,
                sources: sources.get(r.subject_id.as_str()).copied().unwrap_or(0), sources_listed: listed.get(r.subject_id.as_str()).copied().unwrap_or(0), items: None, rev: r.rev,
            }
        })
        .collect();
    out.sort_by(|a, b| (a.name.to_lowercase(), &a.subject_id).cmp(&(b.name.to_lowercase(), &b.subject_id)));
    if with_counts {
        for chunk in out.chunks_mut(50) {
            let mut params = serde_json::Map::new();
            for (i, entry) in chunk.iter().enumerate() {
                params.insert(format!("s{i}"), json!(entry.subject_id));
            }
            let results = port.read(&items_count_sql(chunk.len()), Value::Object(params))?;
            for (i, entry) in chunk.iter_mut().enumerate() {
                entry.items = Some(count_at(&results, i));
            }
        }
    }
    Ok(out)
}

/// True when the fold of the query occurs in the fold of one of the entry's names (or the query is
/// empty).
pub fn matches_query(entry: &SubjectEntry, query: Option<&str>) -> bool {
    let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else { return true };
    let needle = voxvulgi_annotations::fold_tag_name(query);
    entry.names.iter().any(|n| n.fold.contains(&needle)) || fold_titles(&[entry.display.as_str()])[0].contains(&needle)
}

pub fn subject_rows(port: &dyn StorePort, ids: &[String]) -> Result<Vec<SubjectRow>, SbError> {
    subject_rows_by_key(port, ids)
}

pub fn subject_row(port: &dyn StorePort, id: &str) -> Result<Option<SubjectRow>, SbError> {
    Ok(subject_rows_by_key(port, &[id.to_owned()])?.into_iter().next())
}

/// An active subject of `kind` whose display fold is `fold`: the one whose last operation is
/// `op_id` when there is one (a retried create), else the first by id (idx_sb_subject_fold), a fold
/// stored as text before one stored typed (WP-0372); the row answers with the fold it was found by.
pub fn similar_subject(port: &dyn StorePort, kind: SubjectKind, fold: &str, op_id: Option<&str>) -> Result<Option<SubjectRow>, SbError> {
    let found: Vec<Value> = read_at(port, &similar_sql(), json!({"fold": fold, "fold_g": voxvulgi_kernel::text::text(fold)}), 0)?;
    let mut rows = Vec::with_capacity(found.len());
    for value in found {
        let exact = value["exact_fold"].as_bool() != Some(false);
        let row: SubjectRow = serde_json::from_value(value).map_err(|e| SbError::new(ErrorCode::StoreRefused, format!("A subject row cannot be read ({e}); check Diagnostics.")))?;
        rows.push((!exact, SubjectRow { name_fold: fold.to_owned(), ..row }));
    }
    rows.retain(|(_, r)| r.is_active() && r.kind == kind);
    rows.sort_by(|a, b| (a.0, &a.1.subject_id).cmp(&(b.0, &b.1.subject_id)));
    let mut rows: Vec<SubjectRow> = rows.into_iter().map(|(_, r)| r).collect();
    let same_op = rows.iter().position(|r| op_id.is_some() && r.last_op_id.as_deref() == op_id);
    Ok(match same_op {
        Some(i) => Some(rows.swap_remove(i)),
        None => rows.into_iter().next(),
    })
}

/// Linked members of a group (idx_sb_member_group).
pub fn members_of(port: &dyn StorePort, group_id: &str) -> Result<Vec<MemberRow>, SbError> {
    let mut rows: Vec<MemberRow> = read_at(port, &members_of_sql(), json!({"g": group_id}), 0)?;
    rows.retain(|r| r.linked);
    rows.sort_by(|a, b| a.person_id.cmp(&b.person_id));
    Ok(rows)
}

/// Linked groups of a person (idx_sb_member_person).
pub fn groups_of(port: &dyn StorePort, person_id: &str) -> Result<Vec<MemberRow>, SbError> {
    let mut rows: Vec<MemberRow> = read_at(port, &groups_of_sql(), json!({"p": person_id}), 0)?;
    rows.retain(|r| r.linked);
    rows.sort_by(|a, b| a.group_id.cmp(&b.group_id));
    Ok(rows)
}

/// The member row of (group, person), linked or not.
pub fn member_row(port: &dyn StorePort, group_id: &str, person_id: &str) -> Result<Option<MemberRow>, SbError> {
    Ok(member_rows(port, &[member_key(group_id, person_id)])?.into_iter().next())
}

/// Every source-link row of a subject, linked or detached, by source key (idx_sb_source_link_subject).
pub fn links_of(port: &dyn StorePort, subject_id: &str) -> Result<Vec<SourceLinkRow>, SbError> {
    let mut rows: Vec<SourceLinkRow> = read_at(port, &links_of_sql(), json!({"s": subject_id}), 0)?;
    rows.sort_by(|a, b| a.source_key.cmp(&b.source_key));
    Ok(rows)
}

/// Every source-link row of a source (idx_sb_source_link_source): whom it is linked to.
pub fn links_of_source(port: &dyn StorePort, source_key: &str) -> Result<Vec<SourceLinkRow>, SbError> {
    let mut rows: Vec<SourceLinkRow> = read_at(port, &links_of_source_sql(), json!({"k": source_key}), 0)?;
    rows.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
    Ok(rows)
}

/// The link row of (subject, source), linked or not.
pub fn link_row(port: &dyn StorePort, subject_id: &str, source_key: &str) -> Result<Option<SourceLinkRow>, SbError> {
    Ok(link_rows(port, &[link_key_of(subject_id, source_key)])?.into_iter().next())
}

/// Source rows by key, in key order.
pub fn sources(port: &dyn StorePort, keys: &[String]) -> Result<Vec<SourceRow>, SbError> {
    let mut rows = source_rows(port, keys)?;
    rows.sort_by(|a, b| a.source_key.cmp(&b.source_key));
    Ok(rows)
}

/// Sources in one state by key (idx_sb_source_state; WP-0363).
pub const SOURCES_IN_STATE_SQL: &str = "SELECT source_key, service, profile_link, profile_id, label, via, state, added_by, added_at_ms, added_verified, rev, field_save, last_op_id, last_op_hash FROM sb_source WHERE state = $st ORDER BY source_key LIMIT $n;";

/// The sources in `state`, in key order, at most `limit`.
pub fn sources_in_state(port: &dyn StorePort, state: &str, limit: usize) -> Result<Vec<SourceRow>, SbError> {
    read_at(port, SOURCES_IN_STATE_SQL, json!({"st": state, "n": limit}), 0)
}

/// The book rows of `item_ids` in `subject_id`'s book, aligned with `item_ids` (None: no row).
pub fn book_rows(port: &dyn StorePort, subject_id: &str, item_ids: &[String]) -> Result<Vec<Option<BookRow>>, SbError> {
    let keys: Vec<String> = item_ids.iter().map(|id| book_key(subject_id, id)).collect();
    let rows: HashMap<String, BookRow> = book_rows_by_key(port, &keys)?.into_iter().map(|r| (r.item_id.clone(), r)).collect();
    Ok(item_ids.iter().map(|id| rows.get(id).cloned()).collect())
}

/// Every book row of a subject (in the book or not) in item order after `after`, at most `limit`.
pub fn book_rows_all(port: &dyn StorePort, subject_id: &str, after: Option<&str>, limit: usize) -> Result<Vec<BookRow>, SbError> {
    let limit = limit.clamp(1, 1_000);
    match after {
        Some(after) => read_at(port, &book_rows_all_sql(true, limit), json!({"s": subject_id, "after": after}), 0),
        None => read_at(port, &book_rows_all_sql(false, limit), json!({"s": subject_id}), 0),
    }
}

/// Every book row of a subject, walked in pages of 1,000.
pub fn book_rows_every(port: &dyn StorePort, subject_id: &str) -> Result<Vec<BookRow>, SbError> {
    let mut out: Vec<BookRow> = Vec::new();
    loop {
        let after = out.last().map(|r| r.item_id.clone());
        let page = book_rows_all(port, subject_id, after.as_deref(), 1_000)?;
        let done = page.len() < 1_000;
        out.extend(page);
        if done {
            return Ok(out);
        }
    }
}

/// Who marks of tiles (VV-0361-TD-031): per item, up to 3 subject ids whose book holds it (in the
/// book, not hidden in it, the subject active; persons first, then groups, then the rest, each by
/// name) and how many more. Items in no book are absent. IN lists of 32 ids (idx_sb_book_item).
pub fn who_marks(port: &dyn StorePort, item_ids: &[String]) -> Result<HashMap<String, (Vec<String>, usize)>, SbError> {
    let ids: Vec<&String> = item_ids.iter().collect::<BTreeSet<_>>().into_iter().collect();
    let mut pairs: Vec<(String, String)> = Vec::new();
    for request in ids.chunks(IN_BATCH * 16) {
        let batches: Vec<&[&String]> = request.chunks(IN_BATCH).collect();
        let mut params = serde_json::Map::new();
        for (i, batch) in batches.iter().enumerate() {
            params.insert(format!("b{i}"), json!(batch));
        }
        let results = port.read(&who_sql(batches.len()), Value::Object(params))?;
        for result in results {
            let rows: Vec<(String, String)> = serde_json::from_value(result).map_err(|e| voxvulgi_kernel::store_ext::decode(&e.to_string()))?;
            pairs.extend(rows);
        }
    }
    if pairs.is_empty() {
        return Ok(HashMap::new());
    }
    let subject_ids: Vec<String> = pairs.iter().map(|(_, s)| s.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let subjects: HashMap<String, SubjectRow> = subject_rows_by_key(port, &subject_ids)?.into_iter().filter(|r| r.is_active()).map(|r| (r.subject_id.clone(), r)).collect();
    let rank = |s: &SubjectRow| match s.kind {
        SubjectKind::Person => 0,
        SubjectKind::Group => 1,
        _ => 2,
    };
    let mut per_item: HashMap<String, Vec<&SubjectRow>> = HashMap::new();
    for (item, subject) in &pairs {
        if let Some(row) = subjects.get(subject) {
            per_item.entry(item.clone()).or_default().push(row);
        }
    }
    Ok(per_item
        .into_iter()
        .map(|(item, mut list)| {
            list.sort_by(|a, b| (rank(a), &a.name_fold, &a.subject_id).cmp(&(rank(b), &b.name_fold, &b.subject_id)));
            list.dedup_by(|a, b| a.subject_id == b.subject_id);
            let more = list.len().saturating_sub(3);
            (item, (list.iter().take(3).map(|s| s.subject_id.clone()).collect(), more))
        })
        .collect())
}

#[derive(serde::Deserialize)]
pub struct ItemBook {
    #[serde(flatten)]
    pub book: BookRow,
    added_save: Option<String>,
    added_by: Option<String>,
    added_verified: Option<bool>,
}

impl ItemBook {
    pub fn answer(&self) -> Value {
        let b = &self.book;
        let mut row = json!({
            "subject_id": b.subject_id, "in_book": b.in_book, "basis": b.basis, "hidden_in_book": b.hidden_in_book,
            "when_ms": b.book_when_ms, "when_basis": b.when_basis, "upload_at_ms": b.upload_at_ms, "rev": b.rev,
        });
        if b.basis.added && self.added_save.is_some() && self.added_save.as_ref() == b.field_save.get("book_basis") {
            row["added_by"] = json!(self.added_by);
            row["added_verified"] = json!(self.added_verified);
        }
        row
    }
}

/// Every book row of one item (idx_sb_book_item), by subject id.
pub fn item_books(port: &dyn StorePort, item_id: &str) -> Result<Vec<ItemBook>, SbError> {
    let mut rows: Vec<ItemBook> = read_at(port, &item_books_sql(), json!({"i": item_id}), 0)?;
    rows.sort_by(|a, b| a.book.subject_id.cmp(&b.book.subject_id));
    Ok(rows)
}

/// The book line of a subject page: in the book and shown, hidden from the book, shown without an
/// upload date.
pub fn book_counts(port: &dyn StorePort, subject_id: &str) -> Result<BookCounts, SbError> {
    let results = port.read(BOOK_COUNTS_SQL, json!({"s": subject_id}))?;
    Ok(BookCounts { in_book: count_at(&results, 0), hidden_in_book: count_at(&results, 1), undated: count_at(&results, 2) })
}

/// A subject's note row (`sb_note:subject.<subject_id>`), for `subject.get` and the note planner.
pub fn subject_note(port: &dyn StorePort, subject_id: &str) -> Result<Option<NoteRow>, SbError> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        rev: u64,
        last_op_id: Option<String>,
        last_op_hash: Option<String>,
        #[serde(default)]
        updated_at_ms: Option<i64>,
    }
    let rows: Vec<Row> = read_keyed(port, crate::rows::READ_SUBJECT_NOTES_SQL, &[subject_note_key(subject_id)])?;
    Ok(rows.into_iter().next().map(|r| NoteRow { text: r.text.unwrap_or_default(), rev: r.rev, last_op_id: r.last_op_id, last_op_hash: r.last_op_hash, updated_at_ms: r.updated_at_ms.unwrap_or(0) }))
}

/// Active subjects now.
pub fn active_count(port: &dyn StorePort) -> Result<usize, SbError> {
    let rows: Vec<SubjectRow> = read_last(port, &all_subjects_sql(), json!({}))?;
    Ok(rows.iter().filter(|r| r.is_active()).count())
}

/// A create is refused at [`MAX_ACTIVE_SUBJECTS`] active subjects.
pub fn check_new_subject_room(port: &dyn StorePort) -> Result<(), SbError> {
    let n = active_count(port)?;
    if n >= MAX_ACTIVE_SUBJECTS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("There are {n} subjects; delete or merge one before making another.")));
    }
    Ok(())
}

/// A kind change is refused while a member link contradicts it: a person who is a member of a
/// group stays a person, a group with members stays a group.
pub fn check_kind_change(port: &dyn StorePort, row: &SubjectRow, kind: SubjectKind) -> Result<(), SbError> {
    if row.kind == kind {
        return Ok(());
    }
    if row.kind == SubjectKind::Person && !groups_of(port, &row.subject_id)?.is_empty() {
        return Err(SbError::invalid_input(format!("{} is a member of a group; remove her from the group before changing the kind.", row.name)));
    }
    if row.kind == SubjectKind::Group && !members_of(port, &row.subject_id)?.is_empty() {
        return Err(SbError::invalid_input(format!("{} has members; remove them before changing the kind.", row.name)));
    }
    Ok(())
}

/// Adding a member is refused at [`MAX_MEMBERS`] linked members.
pub fn check_member_room(port: &dyn StorePort, group_id: &str) -> Result<(), SbError> {
    let n = members_of(port, group_id)?.len();
    if n >= MAX_MEMBERS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("This group has {MAX_MEMBERS} members; remove one before adding another.")));
    }
    Ok(())
}

/// Linking `adding` more sources is refused past [`MAX_SOURCES`] linked sources (WP-0373: the
/// listings of `sourcebook.source.add` are not counted here; they have [`check_listing_room`]).
pub fn check_source_room(port: &dyn StorePort, subject_id: &str, adding: usize) -> Result<(), SbError> {
    let n = links_of(port, subject_id)?.iter().filter(|r| r.counts()).count();
    if n + adding > MAX_SOURCES {
        return Err(SbError::new(ErrorCode::TooLarge, format!("A subject has at most {MAX_SOURCES} sources ({n} are linked); unlink one before linking more.")));
    }
    Ok(())
}

/// WP-0373: listing `adding` more sources is refused past [`MAX_LISTINGS`] listings of one subject.
pub fn check_listing_room(port: &dyn StorePort, subject_id: &str, adding: usize) -> Result<(), SbError> {
    let n = links_of(port, subject_id)?.iter().filter(|r| r.linked && r.is_listing()).count();
    if n + adding > MAX_LISTINGS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("A subject has at most {MAX_LISTINGS} added sources ({n} are listed); unlink some before adding more.")));
    }
    Ok(())
}
