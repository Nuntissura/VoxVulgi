//! Claims (VV-0365-TD-018 to TD-020): the old lists' facts about a picture kept as one canonical
//! JSON text, and the claimed day taken from them. Nothing here is confirmed; the screen says
//! "Date from the old list".

use serde_json::{json, Map, Value};

use crate::lists::ListRow;
use crate::{MAX_CLAIMS_JSON, MAX_CLAIM_ROWS, MAX_CLAIM_STRING};

/// RFC 8785 text of `value`: object keys sorted by UTF-16 code units, no spaces, the JSON escapes
/// of RFC 8785 and ECMAScript number text (the journal's canonicaliser gives the same bytes for
/// these shapes; `voxvulgi_adopt` cannot name the journal crate).
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => write_number(n, out),
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_value(&map[key.as_str()], out);
            }
            out.push('}');
        }
    }
}

fn write_number(n: &serde_json::Number, out: &mut String) {
    if n.is_i64() || n.is_u64() {
        out.push_str(&n.to_string());
        return;
    }
    let f = n.as_f64().unwrap_or(0.0);
    if f == 0.0 {
        out.push('0');
    } else if f.fract() == 0.0 && f.abs() < 1e21 {
        out.push_str(&format!("{f:.0}"));
    } else if f.abs() >= 1e-6 && f.abs() < 1e21 {
        out.push_str(&format!("{f}"));
    } else {
        let text = format!("{f:e}");
        match text.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => out.push_str(&format!("{m}e+{e}")),
            _ => out.push_str(&text),
        }
    }
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Cuts every string over `MAX_CLAIM_STRING` characters to that many, the last one "…"; true when
/// anything was cut.
fn cut_strings(value: &mut Value) -> bool {
    match value {
        Value::String(s) if s.chars().count() > MAX_CLAIM_STRING => {
            let mut cut: String = s.chars().take(MAX_CLAIM_STRING - 1).collect();
            cut.push('…');
            *s = cut;
            true
        }
        Value::Array(items) => items.iter_mut().fold(false, |any, v| cut_strings(v) | any),
        Value::Object(map) => map.values_mut().fold(false, |any, v| cut_strings(v) | any),
        _ => false,
    }
}

/// The claim object of one row: `{ledger, line}` plus its kept fields; `truncated` true when a
/// string was cut.
pub fn claim_object(row: &ListRow) -> Value {
    let mut object: Map<String, Value> = row.claims.clone();
    object.insert("ledger".into(), json!(row.ledger.as_str()));
    object.insert("line".into(), json!(row.line));
    let mut value = Value::Object(object);
    if cut_strings(&mut value) {
        value["truncated"] = json!(true);
    }
    value
}

/// The canonical JSON array of at most `MAX_CLAIM_ROWS` claim objects (rows in the order given) and
/// at most `MAX_CLAIMS_JSON` bytes, and the number of rows left out.
pub fn claims_json(rows: &[&ListRow]) -> (String, u32) {
    let mut kept: Vec<Value> = Vec::new();
    let mut text = String::from("[]");
    for row in rows.iter().take(MAX_CLAIM_ROWS) {
        kept.push(claim_object(row));
        let candidate = canonical_json(&Value::Array(kept.clone()));
        if candidate.len() > MAX_CLAIMS_JSON {
            kept.pop();
            break;
        }
        text = candidate;
    }
    (text, (rows.len() - kept.len()) as u32)
}

/// WP-0362 (VV-0362-TD-030): the old lists' labels of a picture, for "Confirm N": every
/// `source.event_label` and `source.source_page_title` of the claim rows, in row order.
pub fn labels(claims_json: &str) -> Vec<String> {
    let rows: Vec<Value> = serde_json::from_str(claims_json).unwrap_or_default();
    rows.iter()
        .flat_map(|row| ["event_label", "source_page_title"].map(|field| row.get("source").and_then(|s| s.get(field)).and_then(Value::as_str).map(str::to_owned)))
        .flatten()
        .filter(|t| !t.trim().is_empty())
        .collect()
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// `YYYYMMDD` when it is a calendar day.
fn valid_day(year: u32, month: u32, day: u32) -> Option<u32> {
    (day >= 1 && day <= days_in_month(year, month)).then_some(year * 10_000 + month * 100 + day)
}

/// The day after `yyyymmdd`.
pub fn next_day(yyyymmdd: u32) -> u32 {
    let (y, m, d) = (yyyymmdd / 10_000, yyyymmdd / 100 % 100, yyyymmdd % 100);
    if d < days_in_month(y, m) {
        yyyymmdd + 1
    } else if m < 12 {
        y * 10_000 + (m + 1) * 100 + 1
    } else {
        (y + 1) * 10_000 + 101
    }
}

fn digits(text: Option<&str>) -> Option<u32> {
    let text = text?;
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

/// `YYMMDD` (20YY) as a day.
fn yymmdd(text: &str) -> Option<u32> {
    (text.len() == 6).then_some(())?;
    valid_day(2000 + digits(text.get(..2))?, digits(text.get(2..4))?, digits(text.get(4..))?)
}

fn yyyymmdd(text: &str) -> Option<u32> {
    (text.len() == 8).then_some(())?;
    valid_day(digits(text.get(..4))?, digits(text.get(4..6))?, digits(text.get(6..))?)
}

/// The digit runs of `text` that are bounded by non-digits.
fn digit_runs(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_digit()).filter(|run| !run.is_empty())
}

fn source_text<'a>(row: &'a ListRow, field: &str) -> Option<&'a str> {
    row.claims.get("source").and_then(|s| s.get(field)).and_then(Value::as_str)
}

/// The claimed day (integer YYYYMMDD, 0 when none) and its basis: the first rule, in rule order
/// and then the rows in the order given, that gives a calendar day from 2000-01-01 to the day after
/// `today_yyyymmdd`: (1) `source.event_date` `YYYY-MM-DD`; (2) `source.event_date_token` `YYMMDD`;
/// (3) a 6-digit token in `source.event_label`; (4) `source.event_id` `evt_YYMMDD_` or
/// `evt_YYYYMMDD_`; (5) a 6-digit token in `source.seed_id`; (6) one in `original_filename`.
pub fn claim_day(rows: &[&ListRow], today_yyyymmdd: u32) -> (u32, Option<&'static str>) {
    let tomorrow = next_day(today_yyyymmdd);
    let in_range = |day: u32| (20_000_101..=tomorrow).contains(&day);
    let token = |text: Option<&str>| text.and_then(|t| digit_runs(t).filter_map(yymmdd).find(|d| in_range(*d)));
    type Rule = (&'static str, fn(&ListRow) -> Option<String>);
    let rules: [Rule; 6] = [
        ("event_date", |r| source_text(r, "event_date").map(str::to_owned)),
        ("event_date_token", |r| source_text(r, "event_date_token").map(str::to_owned)),
        ("label", |r| source_text(r, "event_label").map(str::to_owned)),
        ("event_id", |r| source_text(r, "event_id").map(str::to_owned)),
        ("seed", |r| source_text(r, "seed_id").map(str::to_owned)),
        ("file_name", |r| r.claims.get("original_filename").and_then(Value::as_str).map(str::to_owned)),
    ];
    for (basis, get) in rules {
        for row in rows {
            let Some(text) = get(row) else { continue };
            let text = text.trim();
            let day = match basis {
                "event_date" => {
                    let b = text.as_bytes();
                    let shaped = b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && (b.len() == 10 || !b[10].is_ascii_digit());
                    shaped.then(|| valid_day(digits(text.get(..4))?, digits(text.get(5..7))?, digits(text.get(8..10))?)).flatten()
                }
                "event_date_token" => yymmdd(text),
                "event_id" => text.strip_prefix("evt_").and_then(|rest| {
                    let run = rest.split('_').next()?;
                    rest.get(run.len()..)?.starts_with('_').then_some(())?;
                    match run.len() {
                        6 => yymmdd(run),
                        8 => yyyymmdd(run),
                        _ => None,
                    }
                }),
                _ => token(Some(text)),
            };
            if let Some(day) = day.filter(|d| in_range(*d)) {
                return (day, Some(basis));
            }
        }
    }
    (0, None)
}
