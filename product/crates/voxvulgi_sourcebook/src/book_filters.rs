//! The Subject and source filters of the gallery plans and the book marks of tiles (WP-0361
//! decision gallery-filters; VV-0361-TD-030, TD-031). A book view walks `idx_sb_book_when`
//! backward with the keyset cursor `{book_when_ms, item_id}`; "Everything from this source" pages
//! the source's member items in book order like a Find list; with an album the album order wins
//! and with Find the Find order is kept, the book and the source being point-read filters.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Value};
use voxvulgi_kernel::{SbError, StorePort};
use voxvulgi_subjects::rows::{book_key, book_rows_by_key, source_rows, subject_rows_by_key, BookRow};
use voxvulgi_subjects::sync::SubscriptionRef;
use voxvulgi_subjects::{book_plans, reads};

use crate::gallery_plans::{admit, find_page, Cursor, Filters, Listed, Picked, View, WalkRow, MAX_CHUNKS, WALK_CHUNK};

/// At most this many member items of one source are paged (VV-0361-TD-030).
pub const MAX_SOURCE_ITEMS: usize = 20_000;

/// Lists the source of `filters.source_key`: its member items in book order (no source: none).
pub fn resolve_source(port: &dyn StorePort, filters: &mut Filters, subs: &[SubscriptionRef]) -> Result<(), SbError> {
    let Some(key) = filters.source_key.clone() else { return Ok(()) };
    let ids = match source_rows(port, &[key])?.into_iter().next() {
        Some(source) => book_plans::source_items(port, &source, subs, MAX_SOURCE_ITEMS)?,
        None => Vec::new(),
    };
    filters.listed = Some(Arc::new(Listed { plan: "source_items", ids }));
    Ok(())
}

/// WP-0361 D1: the state of a deleted or merged subject (`deleted` or `merged:<target>`); None while
/// it is active or unknown. A retired subject's book shows nothing until Undo brings it back.
pub fn retired_state(port: &dyn StorePort, subject_id: &str) -> Result<Option<String>, SbError> {
    Ok(subject_rows_by_key(port, &[subject_id.to_owned()])?.into_iter().next().filter(|s| !s.is_active()).map(|s| s.state_text()))
}

/// The empty page (plan `subject_retired`) of a request whose subject is retired.
pub(crate) fn retired_page(port: &dyn StorePort, filters: &Filters) -> Result<Option<Picked>, SbError> {
    let Some(subject) = filters.subject_id.as_deref() else { return Ok(None) };
    Ok(retired_state(port, subject)?.map(|_| Picked { rows: Vec::new(), next: None, plan: "subject_retired", chunks: 0, scanned: 0 }))
}

/// The book rows of `ids` in `subject_id`'s book by record key (`sb_book` of a book view's tiles).
pub fn book_marks(port: &dyn StorePort, subject_id: &str, ids: &[String]) -> Result<HashMap<String, BookRow>, SbError> {
    let keys: Vec<String> = ids.iter().map(|id| book_key(subject_id, id)).collect();
    Ok(book_rows_by_key(port, &keys)?.into_iter().map(|r| (r.item_id.clone(), r)).collect())
}

/// Per id of `ids` with a book row: (in the book, hidden from this book).
pub(crate) fn book_state(port: &dyn StorePort, subject_id: &str, ids: &[String]) -> Result<HashMap<String, (bool, bool)>, SbError> {
    Ok(book_marks(port, subject_id, ids)?.into_iter().map(|(id, r)| (id, (r.in_book, r.hidden_in_book))).collect())
}

/// The list filter's items (`resolve_source` or the host must have filled `listed`).
fn listed(filters: &Filters) -> Result<Arc<Listed>, SbError> {
    filters.listed.clone().ok_or_else(|| SbError::invalid_input("The list of this view was not read; open the view again."))
}

/// The ids of `ids` in the list filter's items.
pub(crate) fn in_listed(filters: &Filters, ids: &mut Vec<String>) -> Result<(), SbError> {
    let listed = listed(filters)?;
    let set: HashSet<&str> = listed.ids.iter().map(String::as_str).collect();
    ids.retain(|id| set.contains(id.as_str()));
    Ok(())
}

fn book_cursor(id: &str, when: i64) -> Cursor {
    Cursor { book_when_ms: Some(when), ..Cursor::new(0, id) }
}

/// A book view (`subject_id` without an album): the book rows newest book date first through
/// `idx_sb_book_when` (ties by item id), then the view's rules and the other filters.
pub fn book_when(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let subject = filters.subject_id.as_deref().ok_or_else(|| SbError::invalid_input("A book view needs a subject id."))?;
    if cursor.as_ref().is_some_and(|c| c.book_when_ms.is_none()) {
        return Err(SbError::invalid_input("Send cursor as the next_cursor of the previous page, or null."));
    }
    let mut at = cursor.map(|c| (c.book_when_ms.unwrap_or(0), c.item_id));
    let favourites: HashSet<&str> = favourites.iter().map(String::as_str).collect();
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    while chunks < MAX_CHUNKS {
        let rows = book_plans::book_page(port, subject, view == View::Hidden, at.clone(), WALK_CHUNK)?;
        chunks += 1;
        scanned += rows.len();
        let ids: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
        let admitted = admit(port, view, filters, &favourites, &ids)?;
        for (id, when) in &rows {
            if let Some(row) = admitted.get(id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    return Ok(Picked { rows: picked, next: Some(book_cursor(id, *when)), plan: "book_when", chunks, scanned });
                }
            }
        }
        let exhausted = rows.len() < WALK_CHUNK;
        at = rows.last().map(|(id, when)| (*when, id.clone())).or(at);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "book_when", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: at.map(|(when, id)| book_cursor(&id, when)), plan: "book_when", chunks, scanned })
}

/// "Everything from this source" (WP-0362: an event's, a day range's or a place's items): the
/// list's items in its order, paged like a Find list, under the list's plan name.
pub fn listed_page(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let listed = listed(filters)?;
    let rest = Filters { source_key: None, event_id: None, from_day: None, to_day: None, place: None, listed: None, ..filters.clone() };
    let mut picked = find_page(port, view, &rest, favourites, &listed.ids, cursor, limit)?;
    picked.plan = listed.plan;
    Ok(picked)
}

/// `sb_who` and `sb_who_more` of each id (subjects whose book shows the item, at most 3).
pub fn who_marks(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, (Vec<String>, usize)>, SbError> {
    reads::who_marks(port, ids)
}

/// Adds `sb_who`, `sb_who_more` and, with a book row, `sb_book` to a lean or full row.
pub fn add_marks(row: &mut Value, who: Option<&(Vec<String>, usize)>, book: Option<&BookRow>) {
    row["sb_who"] = json!(who.map_or(&Vec::new(), |w| &w.0));
    row["sb_who_more"] = json!(who.map_or(0, |w| w.1));
    if let Some(b) = book {
        row["sb_book"] = json!({"when_ms": b.book_when_ms, "when_basis": b.when_basis, "upload_at_ms": b.upload_at_ms,
            "hidden_in_book": b.hidden_in_book, "basis": b.basis});
    }
}

/// Whether a walked row passes `book` (in the book; hidden from it only in the Hidden view).
pub(crate) fn book_keeps(view: View, row: &WalkRow, hidden: bool, book: Option<&HashMap<String, (bool, bool)>>) -> Option<bool> {
    let book = book?;
    let (in_book, hidden_here) = book.get(&row.id).copied().unwrap_or((false, false));
    Some(in_book && if view == View::Hidden { hidden || hidden_here } else { !hidden_here })
}
