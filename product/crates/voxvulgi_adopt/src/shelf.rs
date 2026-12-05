//! The "No event yet" shelf (VV-0365-TD-033): a batch's pictures by claimed day, newest first,
//! keyset-paged over idx_sb_capture_lane (batch_id, lane, claim_day, item_id) for one lane or
//! idx_sb_capture_day (batch_id, claim_day, item_id) for the visible lane; hidden and removed read
//! by point reads per walked chunk, as book views do. Every walk fixes the index's leading fields,
//! so its ORDER BY is the index order read backward and LIMIT stops the scan; item_id breaks every
//! tie, so pages never repeat or skip.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_kernel::store_ext::{decode, read_at};
use voxvulgi_kernel::{SbError, StorePort};

use crate::rows::normal_item_id;

/// Rows of one walk statement.
pub const WALK: usize = 400;
/// The lanes a page or the days may ask.
pub const LANES: [&str; 4] = ["kept", "small", "rejects", "visible"];

/// The keyset cursor: the last row's claimed day and item id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShelfCursor {
    pub claim_day: u32,
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfRequest {
    pub batch_id: String,
    /// `kept`, `small`, `rejects` or `visible` (kept and small not hidden).
    pub lane: String,
    /// One claimed day only (0 = no date).
    pub day: Option<u32>,
    pub cursor: Option<ShelfCursor>,
    /// 1 to 400.
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShelfRow {
    #[serde(deserialize_with = "item_id_text")]
    pub item_id: String,
    pub scrape_id: String,
    #[serde(default)]
    pub claim_day: u32,
    #[serde(default)]
    pub claim_day_basis: Option<String>,
    #[serde(default)]
    pub lane: String,
    #[serde(default)]
    pub hidden: bool,
}

fn item_id_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(normal_item_id(&String::deserialize(d)?))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShelfPage {
    pub rows: Vec<ShelfRow>,
    pub next_cursor: Option<ShelfCursor>,
    /// The index the page walked.
    pub plan: String,
}

const COLS: &str = "item_id, scrape_id, claim_day, claim_day_basis, lane";

/// The walk statements: `by_lane` over idx_sb_capture_lane, else idx_sb_capture_day; `day` fixes
/// one claimed day; `cursor` gives the rest of the cursor's day, then (without `day`) what is older.
pub fn walk_sql(by_lane: bool, day: bool, cursor: bool) -> Vec<String> {
    let lane = if by_lane { " AND lane = $l" } else { "" };
    let head = format!("SELECT {COLS} FROM sb_capture WHERE batch_id = $b{lane}");
    match (day, cursor) {
        (true, false) => vec![format!("{head} AND claim_day = $d ORDER BY item_id DESC LIMIT {WALK};")],
        (true, true) => vec![format!("{head} AND claim_day = $d AND item_id < $id ORDER BY item_id DESC LIMIT {WALK};")],
        (false, false) => vec![format!("{head} ORDER BY claim_day DESC, item_id DESC LIMIT {WALK};")],
        (false, true) => vec![
            format!("{head} AND claim_day = $cd AND item_id < $id ORDER BY item_id DESC LIMIT {WALK};"),
            format!("{head} AND claim_day < $cd ORDER BY claim_day DESC, item_id DESC LIMIT {WALK};"),
        ],
    }
}

pub const FLAGS_SQL: &str = "SELECT item_id, hidden_everywhere, removed FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE item_id != NONE;";

#[derive(Deserialize)]
struct Flags {
    #[serde(deserialize_with = "item_id_text")]
    item_id: String,
    #[serde(default)]
    hidden_everywhere: Option<bool>,
    #[serde(default)]
    removed: Option<bool>,
}

/// (hidden, removed) of each item by point reads (absent rows: neither).
fn flags(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, (bool, bool)>, SbError> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(crate::rows::READ_CHUNK) {
        let rows: Vec<Flags> = read_at(port, FLAGS_SQL, json!({"ids": chunk}), 0)?;
        out.extend(rows.into_iter().map(|f| (f.item_id, (f.hidden_everywhere.unwrap_or(false), f.removed.unwrap_or(false)))));
    }
    Ok(out)
}

fn check_lane(lane: &str) -> Result<(), SbError> {
    if LANES.contains(&lane) {
        Ok(())
    } else {
        Err(SbError::invalid_input("Send lane as kept, small, rejects or visible."))
    }
}

/// Whether a row with these flags shows in `lane`: removed never; kept and small without the
/// hidden ones; rejects with them; visible = kept and small not hidden.
fn shows(lane: &str, row_lane: &str, hidden: bool, removed: bool) -> bool {
    !removed
        && match lane {
            "rejects" => true,
            "visible" => row_lane != "rejects" && !hidden,
            _ => !hidden,
        }
}

fn one_walk(port: &dyn StorePort, req: &ShelfRequest, cursor: &Option<ShelfCursor>) -> Result<(Vec<ShelfRow>, bool), SbError> {
    let by_lane = req.lane != "visible";
    let statements = walk_sql(by_lane, req.day.is_some(), cursor.is_some());
    let mut params = json!({"b": req.batch_id, "l": req.lane});
    if let Some(day) = req.day {
        params["d"] = json!(day);
    }
    if let Some(c) = cursor {
        params["cd"] = json!(c.claim_day);
        params["id"] = json!(c.item_id);
    }
    let results = port.read(&statements.join("\n"), params)?;
    let mut rows: Vec<ShelfRow> = Vec::new();
    for result in results.into_iter().take(statements.len()) {
        let part: Vec<ShelfRow> = serde_json::from_value(result).map_err(|e| decode(&e.to_string()))?;
        rows.extend(part);
        if rows.len() >= WALK {
            break;
        }
    }
    rows.truncate(WALK);
    let exhausted = rows.len() < WALK;
    Ok((rows, exhausted))
}

/// One page of a batch's pictures: newest claimed day first, ties by item id descending.
pub fn shelf_page(port: &dyn StorePort, req: &ShelfRequest) -> Result<ShelfPage, SbError> {
    check_lane(&req.lane)?;
    if req.limit == 0 || req.limit > WALK {
        return Err(SbError::invalid_input("Ask for 1 to 400 pictures at once."));
    }
    let mut out: Vec<ShelfRow> = Vec::new();
    let mut cursor = req.cursor.clone();
    loop {
        let (walked, exhausted) = one_walk(port, req, &cursor)?;
        if walked.is_empty() {
            cursor = None;
            break;
        }
        let ids: Vec<String> = walked.iter().map(|r| r.item_id.clone()).collect();
        let marks = flags(port, &ids)?;
        let walked_len = walked.len();
        for (i, mut row) in walked.into_iter().enumerate() {
            cursor = Some(ShelfCursor { claim_day: row.claim_day, item_id: row.item_id.clone() });
            let (hidden, removed) = marks.get(&row.item_id).copied().unwrap_or((false, false));
            if shows(&req.lane, &row.lane, hidden, removed) {
                row.hidden = hidden;
                out.push(row);
                if out.len() == req.limit {
                    let at_end = exhausted && i + 1 == walked_len;
                    return Ok(ShelfPage { rows: out, next_cursor: if at_end { None } else { cursor }, plan: index_name(req).into() });
                }
            }
        }
        if exhausted {
            cursor = None;
            break;
        }
    }
    Ok(ShelfPage { rows: out, next_cursor: cursor, plan: index_name(req).into() })
}

fn index_name(req: &ShelfRequest) -> &'static str {
    if req.lane == "visible" { "idx_sb_capture_day" } else { "idx_sb_capture_lane" }
}

pub fn days_sql(by_lane: bool) -> String {
    let lane = if by_lane { " AND lane = $l" } else { "" };
    format!("SELECT item_id, claim_day, lane FROM sb_capture WHERE batch_id = $b{lane};")
}

#[derive(Deserialize)]
struct DayRow {
    #[serde(deserialize_with = "item_id_text")]
    item_id: String,
    #[serde(default)]
    claim_day: u32,
    #[serde(default)]
    lane: String,
}

/// (claimed day, pictures shown in `lane`) newest first; day 0 (no date) last.
pub fn shelf_days(port: &dyn StorePort, batch_id: &str, lane: &str) -> Result<Vec<(u32, u64)>, SbError> {
    check_lane(lane)?;
    let rows: Vec<DayRow> = read_at(port, &days_sql(lane != "visible"), json!({"b": batch_id, "l": lane}), 0)?;
    let ids: Vec<String> = rows.iter().map(|r| r.item_id.clone()).collect();
    let marks = flags(port, &ids)?;
    let mut days: BTreeMap<u32, u64> = BTreeMap::new();
    for row in rows {
        let (hidden, removed) = marks.get(&row.item_id).copied().unwrap_or((false, false));
        if shows(lane, &row.lane, hidden, removed) {
            *days.entry(row.claim_day).or_default() += 1;
        }
    }
    let mut out: Vec<(u32, u64)> = days.iter().rev().filter(|(d, _)| **d != 0).map(|(d, n)| (*d, *n)).collect();
    if let Some(n) = days.get(&0) {
        out.push((0, *n));
    }
    Ok(out)
}

/// Every shelf statement with sample parameters, for the EXPLAIN tests: (name, sql, params).
pub fn plan_statements() -> Vec<(&'static str, String, Value)> {
    let b = "0".repeat(64);
    let id = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    let lane = json!({"b": b, "l": "kept"});
    let lane_cursor = json!({"b": b, "l": "kept", "cd": 20_260_404, "id": id});
    let lane_day = json!({"b": b, "l": "kept", "d": 20_260_404, "id": id});
    let all = json!({"b": b});
    let all_cursor = json!({"b": b, "cd": 20_260_404, "id": id});
    let all_day = json!({"b": b, "d": 20_260_404, "id": id});
    let one = |by_lane, day, cursor| walk_sql(by_lane, day, cursor)[0].clone();
    let two = |by_lane| walk_sql(by_lane, false, true)[1].clone();
    vec![
        ("shelf_lane_first", one(true, false, false), lane.clone()),
        ("shelf_lane_same_day", one(true, false, true), lane_cursor.clone()),
        ("shelf_lane_older", two(true), lane_cursor),
        ("shelf_lane_day_first", one(true, true, false), lane_day.clone()),
        ("shelf_lane_day_next", one(true, true, true), lane_day),
        ("shelf_day_first", one(false, false, false), all.clone()),
        ("shelf_day_same_day", one(false, false, true), all_cursor.clone()),
        ("shelf_day_older", two(false), all_cursor),
        ("shelf_day_day_first", one(false, true, false), all_day.clone()),
        ("shelf_day_day_next", one(false, true, true), all_day),
        ("shelf_days_lane", days_sql(true), lane),
        ("shelf_days_all", days_sql(false), all.clone()),
        ("batch_counts", crate::commands::COUNTS_SQL.to_owned(), all),
        ("captures_of_item", format!("SELECT {} FROM sb_capture WHERE item_id = $item_id LIMIT 4;", crate::rows::CAPTURE_COLS), json!({"item_id": id})),
    ]
}
