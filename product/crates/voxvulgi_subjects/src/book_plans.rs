//! Book and source plans for the gallery (lead decision gallery-filters; VV-0361-TD-030): the
//! book page over idx_sb_book_when read backward with the keyset cursor `{book_when_ms, item_id}`
//! (item_id breaks every tie, so pages never repeat or skip: the WP-0360 D9 lesson), the book as a
//! point-read filter, and "Everything from this source".

use crate::archiver::{available, members, upload_dates};
use crate::rows::{book_key, book_rows_by_key, BookRow, SourceRow};
use crate::sync::{matching_subscriptions, SubscriptionRef};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::{SbError, StorePort};

/// Candidates of one book statement.
pub const BOOK_CHUNK: usize = 400;

/// One walk of a book over idx_sb_book_when (subject_id, in_book, hidden_in_book, book_when_ms,
/// item_id; decision D-2026-12-04-wp0361-book-index), newest first, ties by item id: the rows in
/// the book whose `hidden_in_book` is `hidden`. Without a cursor one statement; with `$w` and `$id`
/// two: the rest of the cursor's instant, then what is older. Every statement fixes the index's
/// first three fields, so its ORDER BY is the index order read backward and LIMIT stops the scan.
pub fn book_walk_sql(cursor: bool, hidden: bool) -> String {
    let size = BOOK_CHUNK;
    if cursor {
        format!(
            "SELECT VALUE [item_id, book_when_ms] FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = {hidden} AND book_when_ms = $w AND item_id < $id ORDER BY item_id DESC LIMIT {size};\n\
             SELECT VALUE [item_id, book_when_ms] FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = {hidden} AND book_when_ms < $w ORDER BY book_when_ms DESC, item_id DESC LIMIT {size};"
        )
    } else {
        format!("SELECT VALUE [item_id, book_when_ms] FROM sb_book_item WHERE subject_id = $s AND in_book = true AND hidden_in_book = {hidden} ORDER BY book_when_ms DESC, item_id DESC LIMIT {size};")
    }
}

/// The book walk (rows in the book and not hidden in it).
pub fn book_when_sql(cursor: bool) -> String {
    book_walk_sql(cursor, false)
}

/// The walk of the rows hidden from the book (in it, `hidden_in_book` true). The Hidden view of a
/// book merges it with [`book_when_sql`] (the caller keeps the rows hidden from the book and the
/// items hidden everywhere), so both walks stay on the index.
pub fn book_hidden_sql(cursor: bool) -> String {
    book_walk_sql(cursor, true)
}

/// Up to [`BOOK_CHUNK`] rows of one walk after `cursor`.
fn walk(port: &dyn StorePort, subject_id: &str, hidden: bool, cursor: &Option<(i64, String)>) -> Result<Vec<(String, i64)>, SbError> {
    let rows: Vec<(String, i64)> = match cursor {
        None => read_at(port, &book_walk_sql(false, hidden), json!({"s": subject_id}), 0)?,
        Some((when, id)) => {
            let results = port.read(&book_walk_sql(true, hidden), json!({"s": subject_id, "w": when, "id": id}))?;
            let mut rows = Vec::new();
            for result in results {
                let part: Vec<(String, i64)> = serde_json::from_value(result).map_err(|e| voxvulgi_kernel::store_ext::decode(&e.to_string()))?;
                rows.extend(part);
                if rows.len() >= BOOK_CHUNK {
                    break;
                }
            }
            rows
        }
    };
    Ok(rows.into_iter().take(BOOK_CHUNK).collect())
}

/// Up to `limit` (item id, book_when_ms) of a book after `cursor`, newest first, ties by item id.
/// `hidden_view` walks every row in the book (shown and hidden from it, two index walks merged),
/// for the Hidden view.
pub fn book_page(port: &dyn StorePort, subject_id: &str, hidden_view: bool, cursor: Option<(i64, String)>, limit: usize) -> Result<Vec<(String, i64)>, SbError> {
    let mut out: Vec<(String, i64)> = Vec::new();
    let mut cursor = cursor;
    while out.len() < limit {
        let mut rows = walk(port, subject_id, false, &cursor)?;
        let mut done = rows.len() < BOOK_CHUNK;
        if hidden_view {
            let hidden = walk(port, subject_id, true, &cursor)?;
            done &= hidden.len() < BOOK_CHUNK;
            rows.extend(hidden);
            rows.sort_by(|a, b| (b.1, &b.0).cmp(&(a.1, &a.0)));
            rows.truncate(BOOK_CHUNK);
            done &= rows.len() < BOOK_CHUNK;
        }
        let Some(last) = rows.last().cloned() else { break };
        out.extend(rows);
        cursor = Some((last.1, last.0));
        if done {
            break;
        }
    }
    out.truncate(limit);
    Ok(out)
}

/// The ids among `ids` that are in the subject's book and not hidden in it (point reads by record
/// key), for a book used as a filter (album order, Find).
pub fn in_books(port: &dyn StorePort, subject_id: &str, ids: &[String]) -> Result<HashSet<String>, SbError> {
    Ok(book_flags(port, subject_id, ids)?.into_values().filter(|r| r.in_book && !r.hidden_in_book).map(|r| r.item_id).collect())
}

/// The book rows of `ids` in the subject's book (any state), by item id.
pub fn book_flags(port: &dyn StorePort, subject_id: &str, ids: &[String]) -> Result<HashMap<String, BookRow>, SbError> {
    let keys: Vec<String> = ids.iter().map(|id| book_key(subject_id, id)).collect();
    Ok(book_rows_by_key(port, &keys)?.into_iter().map(|r| (r.item_id.clone(), r)).collect())
}

/// "Everything from this source": the source's member items in the library (available), each once,
/// sorted like a book (upload date, else download date, newest first, ties by item id), at most
/// `cap + 1` ids (more than `cap` tells the caller the view is over its cap).
pub fn source_items(port: &dyn StorePort, source: &SourceRow, subs: &[SubscriptionRef], cap: usize) -> Result<Vec<String>, SbError> {
    let matching = matching_subscriptions(source, subs);
    let mut identity_of: BTreeMap<String, (String, String)> = BTreeMap::new();
    for sub in &matching {
        for m in members(port, &sub.subscription_id)? {
            if let Some(id) = m.library_item_id {
                identity_of.entry(id).or_insert((m.service, m.media_id));
            }
        }
    }
    let ids: Vec<String> = identity_of.keys().cloned().collect();
    let created = available(port, &ids)?;
    let present: Vec<(String, String)> = created.keys().filter_map(|id| identity_of.get(id).cloned()).collect();
    let uploads = upload_dates(port, &present, &matching.iter().map(|s| s.subscription_id.clone()).collect::<Vec<_>>())?;
    let mut sorted: Vec<(i64, String)> = created
        .iter()
        .map(|(id, at)| (identity_of.get(id).and_then(|k| uploads.get(k).copied()).unwrap_or(*at), id.clone()))
        .collect();
    sorted.sort_by(|a, b| b.cmp(a));
    Ok(sorted.into_iter().take(cap.saturating_add(1)).map(|(_, id)| id).collect())
}

/// The statements of this module and the who marks, for the store test's EXPLAIN (name, SQL).
pub fn plan_statements() -> Vec<(&'static str, String)> {
    let first_cursor = book_when_sql(true);
    let mut parts = first_cursor.lines();
    vec![
        ("book_when_first", book_when_sql(false)),
        ("book_when_same_instant", parts.next().unwrap_or_default().trim().to_owned()),
        ("book_when_older", parts.next().unwrap_or_default().trim().to_owned()),
        ("book_hidden_first", book_hidden_sql(false)),
        ("book_hidden_same_instant", book_hidden_sql(true).lines().next().unwrap_or_default().trim().to_owned()),
        ("book_hidden_older", book_hidden_sql(true).lines().nth(1).unwrap_or_default().trim().to_owned()),
        ("book_rows_of_subject", crate::reads::book_rows_all_sql(false, 1_000)),
        ("item_books", crate::reads::item_books_sql()),
        ("who_marks", crate::reads::who_sql(1).trim().to_owned()),
        ("book_counts", crate::reads::BOOK_COUNTS_SQL.lines().next().unwrap_or_default().to_owned()),
        ("members", crate::archiver::MEMBERS_SQL.to_owned()),
        ("metadata_by_key", crate::archiver::METADATA_BY_KEY_SQL.to_owned()),
    ]
}
