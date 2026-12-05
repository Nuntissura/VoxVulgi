//! The old job's lists, streamed line by line (VV-0365-TD-007): each row keeps only the claim
//! fields of VV-0365-TD-018; a line that does not parse is counted with its line number.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::SbError;

use crate::fs::JobFs;
use crate::job::Lane;
use crate::MAX_SAMPLE_NAMES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerName {
    MediaItems,
    Sub1080,
}

impl LedgerName {
    pub fn as_str(self) -> &'static str {
        match self {
            LedgerName::MediaItems => "media_items",
            LedgerName::Sub1080 => "sub1080",
        }
    }
}

/// One list row: where it is, the file name it names, its claimed sha256 and its claim fields
/// (top-level fields of the allow-list, and `source` holding the allowed source fields).
#[derive(Debug, Clone, PartialEq)]
pub struct ListRow {
    pub ledger: LedgerName,
    pub line: u64,
    pub file_name: Option<String>,
    pub sha256: Option<String>,
    pub claims: Map<String, Value>,
    /// The folder the row places its file in (from `current_path`, else `current_lane`; the
    /// supplemental list: small), None for a folder this reader does not read.
    pub lane: Option<Lane>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ListStats {
    pub rows: u64,
    pub unreadable_lines: u64,
    /// SHA-256 of the list file's bytes.
    pub sha256: String,
    /// The first unreadable line numbers (at most 200).
    pub unreadable_sample: Vec<u64>,
    /// The first `task_id` a row names.
    pub task_id: Option<String>,
}

/// One account of the roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RosterAccount {
    pub handle: String,
    pub uid: String,
    pub kind: String,
}

/// Top-level claim fields kept from a row.
pub const CLAIM_FIELDS: [&str; 12] = [
    "item_id", "sub1080_item_id", "canonical_filename", "original_filename", "current_lane", "review_status", "gate_result", "width", "height", "short_side",
    "sha256", "accepted_at",
];
/// Fields of `source` kept from a row.
pub const SOURCE_FIELDS: [&str; 13] = [
    "direct_url", "source_url", "source_status_url", "source_page_title", "source_family", "source_account", "event_date", "event_date_token", "event_label",
    "event_id", "event_type", "seed_id", "target_subject",
];

/// The file name a row names: its `canonical_filename`, else the file name of `current_path`.
fn file_name_of(row: &Map<String, Value>) -> Option<String> {
    let text = |k: &str| row.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    text("canonical_filename").or_else(|| text("current_path").and_then(|p| p.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(str::to_owned)))
}

/// The lane a row places its file in.
fn lane_of(row: &Map<String, Value>, ledger: LedgerName) -> Option<Lane> {
    let text = |k: &str| row.get(k).and_then(Value::as_str).map(|t| t.trim().replace('\\', "/").to_ascii_lowercase());
    if let Some(path) = text("current_path").filter(|p| !p.is_empty()) {
        let dir = path.rsplit_once('/').map(|(d, _)| d.trim_end_matches('/').to_owned()).unwrap_or_default();
        return Lane::ALL.into_iter().find(|lane| dir == lane.folder() || dir.ends_with(&format!("/{}", lane.folder())));
    }
    match text("current_lane").as_deref() {
        Some("accepted") | Some("kept") => Some(Lane::Kept),
        Some("operator_rejects") | Some("operator_rejected") | Some("rejects") => Some(Lane::Rejects),
        Some("supplemental_sub1080_unique_images") | Some("sub1080") | Some("small") => Some(Lane::Small),
        Some(_) => None,
        None if ledger == LedgerName::Sub1080 => Some(Lane::Small),
        None => None,
    }
}

fn keep_claims(row: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for field in CLAIM_FIELDS {
        if let Some(v) = row.get(field).filter(|v| !v.is_null()) {
            out.insert(field.to_owned(), v.clone());
        }
    }
    if let Some(Value::Object(source)) = row.get("source") {
        let kept: Map<String, Value> = SOURCE_FIELDS.iter().filter_map(|f| source.get(*f).filter(|v| !v.is_null()).map(|v| ((*f).to_owned(), v.clone()))).collect();
        if !kept.is_empty() {
            out.insert("source".into(), Value::Object(kept));
        }
    }
    out
}

/// A reader that hashes every byte read through it.
struct Hashing<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

fn unreadable(path: &Path, why: impl std::fmt::Display) -> SbError {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    SbError::invalid_input(format!("The old job's list {name} cannot be read ({why}); check the folder and try again."))
}

/// Streams one list: rows with their claims, and the counts.
pub fn read_list(fs: &dyn JobFs, path: &Path, ledger: LedgerName) -> Result<(Vec<ListRow>, ListStats), SbError> {
    let file = fs.open(path).map_err(|e| unreadable(path, e))?;
    let mut reader = BufReader::with_capacity(1 << 20, Hashing { inner: file, hasher: Sha256::new() });
    let (mut rows, mut stats) = (Vec::new(), ListStats::default());
    let mut buf = Vec::new();
    let mut line = 0u64;
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|e| unreadable(path, e))?;
        if n == 0 {
            break;
        }
        line += 1;
        let text = String::from_utf8_lossy(&buf);
        if text.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(text.trim()) {
            Ok(Value::Object(row)) => {
                stats.rows += 1;
                let sha256 = row.get("sha256").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase());
                if stats.task_id.is_none() {
                    stats.task_id = row.get("task_id").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
                }
                rows.push(ListRow { ledger, line, file_name: file_name_of(&row), sha256, claims: keep_claims(&row), lane: lane_of(&row, ledger) });
            }
            _ => {
                stats.unreadable_lines += 1;
                if stats.unreadable_sample.len() < MAX_SAMPLE_NAMES {
                    stats.unreadable_sample.push(line);
                }
            }
        }
    }
    stats.sha256 = hex::encode(reader.into_inner().hasher.finalize());
    Ok((rows, stats))
}

/// The roster's accounts `{handle, uid, type}` and the file's SHA-256.
pub fn read_roster_hashed(fs: &dyn JobFs, path: &Path) -> Result<(Vec<RosterAccount>, String), SbError> {
    let mut bytes = Vec::new();
    fs.open(path).and_then(|f| f.take(4 * 1024 * 1024).read_to_end(&mut bytes)).map_err(|e| unreadable(path, e))?;
    let sha = hex::encode(Sha256::digest(&bytes));
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| unreadable(path, e))?;
    let text = |v: &Value, k: &str| match v.get(k) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let mut accounts: Vec<RosterAccount> = value.get("accounts").and_then(Value::as_array).map(|list| {
        list.iter().map(|a| RosterAccount { handle: text(a, "handle").trim_start_matches('@').to_owned(), uid: text(a, "uid"), kind: text(a, "type") })
            .filter(|a| !a.handle.is_empty())
            .collect()
    }).unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    accounts.retain(|a| seen.insert(a.handle.to_ascii_lowercase()));
    Ok((accounts, sha))
}

/// The roster's accounts `{handle, uid, type}`.
pub fn read_roster(fs: &dyn JobFs, path: &Path) -> Result<Vec<RosterAccount>, SbError> {
    read_roster_hashed(fs, path).map(|(accounts, _)| accounts)
}
