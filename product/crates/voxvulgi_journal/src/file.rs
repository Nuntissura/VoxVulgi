//! The primary journal folder: segments, append with one write and one sync per chunk,
//! checkpoints, void lines, tail reads and status.

use crate::line::{decode_line, encode_line, line_sha256, verify_chain, Line, MAX_LINE_BYTES, ZERO_PREV};
use crate::status::{same_volume, write_status_file, JournalStatus, StatusFile};
use crate::JournalError;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use voxvulgi_kernel::{EntryDraft, EntryKind};

/// A segment is closed when the next chunk would take it past this size. WP-0360 D8
/// (VV-0360-TD-038): 8 MiB (64 MiB before), so `Journal::open`, which reads and checks the whole
/// last segment, stays short; a last segment already at or above this size (written by an earlier
/// build) is closed at open and the next chunk starts a new segment.
pub const SEGMENT_MAX_BYTES: u64 = 8_388_608;
/// A checkpoint line follows every this many other lines.
pub const CHECKPOINT_EVERY: u64 = 100;
/// save_id of lines that belong to no save (checkpoints, voids of lines no longer in memory).
pub(crate) const NIL_SAVE_ID: &str = "00000000-0000-0000-0000-000000000000";
pub(crate) const SYSTEM_ACTOR: &str = "voxvulgi";
const RECENT_LINES: usize = 4096;
const TAIL_WINDOW: u64 = 4 * MAX_LINE_BYTES as u64 + 4;
/// Bytes read per step when a tail read walks a segment backward from its end (WP-0360 D7).
const TAIL_BLOCK: u64 = 256 * 1024;

pub struct JournalConfig {
    pub primary_dir: PathBuf,
    pub mirror_dir: PathBuf,
    pub segment_max_bytes: u64,
    pub checkpoint_every: u64,
}

impl JournalConfig {
    /// Defaults: segments of 8 MiB ([`SEGMENT_MAX_BYTES`]), a checkpoint every 100 lines.
    pub fn new(primary_dir: PathBuf, mirror_dir: PathBuf) -> Self {
        JournalConfig { primary_dir, mirror_dir, segment_max_bytes: SEGMENT_MAX_BYTES, checkpoint_every: CHECKPOINT_EVERY }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Appended {
    pub seq: u64,
    pub sha256: String,
}

pub(crate) fn segment_name(number: u32) -> String {
    format!("sbj_{number:08}.jsonl")
}

pub(crate) fn segment_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("sbj_")?.strip_suffix(".jsonl")?;
    (digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

pub(crate) fn list_segments(dir: &Path) -> io::Result<Vec<(u32, PathBuf)>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(number) = entry.file_name().to_str().and_then(segment_number) {
            out.push((number, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// Complete lines (each ending in `\n`) and the byte length they cover; a trailing fragment
/// without `\n` (a torn write) is not a line.
pub(crate) fn complete_lines(bytes: &[u8]) -> (Vec<&[u8]>, usize) {
    let mut lines = Vec::new();
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            lines.push(&bytes[start..=i]);
            start = i + 1;
        }
    }
    (lines, start)
}

pub(crate) fn read_range(path: &Path, start: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity(len as usize);
    file.take(len).read_to_end(&mut buf)?;
    Ok(buf)
}

/// The last complete line of a file (with its `\n`) and the length of the complete part.
pub(crate) fn tail_line(path: &Path) -> io::Result<(Option<Vec<u8>>, u64)> {
    let len = fs::metadata(path)?.len();
    let window = len.min(TAIL_WINDOW);
    let bytes = read_range(path, len - window, window)?;
    let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else {
        if window == len {
            return Ok((None, 0));
        }
        return Err(io::Error::other("no line end near the end of the segment"));
    };
    let complete = len - window + end as u64 + 1;
    let start = bytes[..end].iter().rposition(|b| *b == b'\n').map(|i| i + 1);
    match start {
        Some(start) => Ok((Some(bytes[start..=end].to_vec()), complete)),
        None if window == len => Ok((Some(bytes[..=end].to_vec()), complete)),
        None => Err(io::Error::other("line longer than the tail window")),
    }
}

fn first_line(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let bytes = read_range(path, 0, MAX_LINE_BYTES as u64 + 2)?;
    Ok(bytes.iter().position(|b| *b == b'\n').map(|end| bytes[..=end].to_vec()))
}

fn corrupt_at(segment: &str, line: u64, error: JournalError) -> JournalError {
    match error {
        JournalError::Corrupt { reason, .. } => JournalError::Corrupt { segment: segment.to_owned(), line, reason },
        JournalError::TooLarge { bytes } => JournalError::Corrupt { segment: segment.to_owned(), line, reason: format!("line of {bytes} bytes") },
        JournalError::IntegerTooLarge => JournalError::Corrupt { segment: segment.to_owned(), line, reason: "integer above 9007199254740991".into() },
        other => other,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Segment {
    pub number: u32,
    pub first_seq: Option<u64>,
    /// Bytes of complete lines (a torn fragment is not counted).
    pub bytes: u64,
}

struct Recent {
    seq: u64,
    save_id: String,
    op_id: Option<String>,
    actor_verified: bool,
}

pub(crate) struct Primary {
    pub segments: Vec<Segment>,
    active: Option<File>,
    active_number: u32,
    pub last: Option<Appended>,
    pub last_checkpoint_seq: u64,
    since_checkpoint: u64,
    row_counts: BTreeMap<String, u64>,
    recent: VecDeque<Recent>,
    /// The store id every checkpoint written from now on carries (`Journal::set_store_id`).
    store_id: Option<String>,
    /// The store id of the last checkpoint found at open or written since.
    bound_store_id: Option<String>,
    poisoned: Option<String>,
    writes: u64,
    syncs: u64,
    fail_next_write: bool,
}

impl Primary {
    fn last_seq(&self) -> u64 {
        self.last.as_ref().map(|a| a.seq).unwrap_or(0)
    }
    fn prev(&self) -> String {
        self.last.as_ref().map(|a| a.sha256.clone()).unwrap_or_else(|| ZERO_PREV.to_owned())
    }
}

struct Encoded {
    bytes: Vec<u8>,
    appended: Appended,
    save_id: String,
    op_id: Option<String>,
    actor_verified: bool,
    checkpoint: Option<Option<String>>,
}

struct Batch {
    next_seq: u64,
    prev: String,
    items: Vec<Encoded>,
}

impl Batch {
    fn new(p: &Primary) -> Batch {
        Batch { next_seq: p.last_seq() + 1, prev: p.prev(), items: Vec::new() }
    }
    fn push(&mut self, draft: &EntryDraft) -> Result<Appended, JournalError> {
        let bytes = encode_line(self.next_seq, &self.prev, draft)?;
        let appended = Appended { seq: self.next_seq, sha256: line_sha256(&bytes) };
        self.prev = appended.sha256.clone();
        self.next_seq += 1;
        self.items.push(Encoded {
            bytes,
            appended: appended.clone(),
            save_id: draft.save_id.clone(),
            op_id: draft.op_id.clone(),
            actor_verified: draft.actor_verified,
            checkpoint: (draft.kind == EntryKind::Checkpoint).then(|| draft.after.get("store_id").and_then(Value::as_str).map(str::to_owned)),
        });
        Ok(appended)
    }
    fn last_seq(&self) -> u64 {
        self.next_seq - 1
    }
}

/// A checkpoint line; with a store id its `after` is `{"last_seq","rows","store_id"}` (WP-0364
/// store binding, VV-0364-TD-007), else `{"last_seq","rows"}` as written before WP-0364.
fn checkpoint_draft(last_seq: u64, rows: &BTreeMap<String, u64>, store_id: Option<&str>, at_ms: i64) -> EntryDraft {
    let mut after = json!({"last_seq": last_seq, "rows": rows});
    if let Some(store_id) = store_id {
        after["store_id"] = json!(store_id);
    }
    EntryDraft {
        kind: EntryKind::Checkpoint,
        key: Map::new(),
        field: String::new(),
        rev: 0,
        after,
        save_id: NIL_SAVE_ID.into(),
        op_id: None,
        actor: SYSTEM_ACTOR.into(),
        actor_verified: true,
        at_ms,
    }
}

/// The store id a checkpoint line names (absent on checkpoints written before WP-0364).
pub(crate) fn store_id_of(line: &Line) -> Option<String> {
    line.after.get("store_id").and_then(Value::as_str).map(str::to_owned)
}

fn rows_of(line: &Line) -> BTreeMap<String, u64> {
    line.after
        .get("rows")
        .and_then(Value::as_object)
        .map(|rows| rows.iter().filter_map(|(k, v)| Some((k.clone(), v.as_u64()?))).collect())
        .unwrap_or_default()
}

fn default_rows() -> BTreeMap<String, u64> {
    BTreeMap::from([("sb_item".to_string(), 0), ("sb_note".to_string(), 0)])
}

pub struct Journal {
    pub(crate) config: JournalConfig,
    pub(crate) primary: Mutex<Primary>,
    pub(crate) mirror: Mutex<()>,
    pub(crate) mirror_last_seq: AtomicU64,
    pub(crate) read_bytes: AtomicU64,
}

impl Journal {
    /// Open (create) the primary folder, verify the last segment's chain, find the last line and
    /// the last checkpoint. A torn last line (crash mid-write) is left in place and new lines go
    /// to the next segment.
    pub fn open(config: JournalConfig) -> Result<Journal, JournalError> {
        let dir = config.primary_dir.clone();
        let unavailable = |e: io::Error| JournalError::Unavailable { dir: dir.clone(), reason: e.to_string() };
        fs::create_dir_all(&dir).map_err(unavailable)?;
        if !dir.is_dir() {
            return Err(JournalError::Unavailable { dir, reason: "not a folder".into() });
        }
        let files = list_segments(&dir).map_err(unavailable)?;
        let mut segments = Vec::with_capacity(files.len());
        let mut previous_tail: Option<Vec<u8>> = None;
        let mut last: Option<Appended> = None;
        let mut torn = false;
        let mut checkpoint: Option<Line> = None;
        let mut recent = VecDeque::new();
        let count = files.len();
        for (index, (number, path)) in files.iter().enumerate() {
            let name = segment_name(*number);
            if index + 1 < count {
                let first = first_line(path).map_err(unavailable)?;
                let first_seq = match first {
                    Some(bytes) => Some(decode_line(&bytes).map_err(|e| corrupt_at(&name, 1, e))?.seq),
                    None => None,
                };
                let (tail, complete) = tail_line(path).map_err(unavailable)?;
                if index + 2 == count {
                    previous_tail = tail;
                }
                segments.push(Segment { number: *number, first_seq, bytes: complete });
                continue;
            }
            let bytes = fs::read(path).map_err(unavailable)?;
            let (raw, complete) = complete_lines(&bytes);
            torn = complete < bytes.len();
            let mut pairs = Vec::with_capacity(raw.len() + 1);
            if let Some(tail) = previous_tail.take() {
                let line = decode_line(&tail).map_err(|e| corrupt_at(&name, 0, e))?;
                pairs.push((tail, line));
            }
            for (i, line_bytes) in raw.iter().enumerate() {
                let line = decode_line(line_bytes).map_err(|e| corrupt_at(&name, i as u64 + 1, e))?;
                pairs.push((line_bytes.to_vec(), line));
            }
            verify_chain(&pairs)?;
            for (_, line) in &pairs {
                if line.kind == EntryKind::Checkpoint {
                    checkpoint = Some(line.clone());
                }
            }
            for (line_bytes, line) in pairs.iter().rev().take(RECENT_LINES).rev() {
                recent.push_back(Recent { seq: line.seq, save_id: line.save_id.clone(), op_id: line.op_id.clone(), actor_verified: line.actor_verified });
                last = Some(Appended { seq: line.seq, sha256: line_sha256(line_bytes) });
            }
            let first_seq = raw.first().map(|_| pairs[pairs.len() - raw.len()].1.seq);
            segments.push(Segment { number: *number, first_seq, bytes: complete as u64 });
        }
        if checkpoint.is_none() {
            for segment in segments.iter().rev().skip(1) {
                let bytes = fs::read(dir.join(segment_name(segment.number))).map_err(unavailable)?;
                let (raw, _) = complete_lines(&bytes[..segment.bytes as usize]);
                if let Some(line) = raw.iter().rev().filter_map(|b| decode_line(b).ok()).find(|l| l.kind == EntryKind::Checkpoint) {
                    checkpoint = Some(line);
                    break;
                }
            }
        }
        let last_seq = last.as_ref().map(|a| a.seq).unwrap_or(0);
        let last_checkpoint_seq = checkpoint.as_ref().map(|l| l.seq).unwrap_or(0);
        let row_counts = checkpoint.as_ref().map(rows_of).filter(|r| !r.is_empty()).unwrap_or_else(default_rows);
        let bound_store_id = checkpoint.as_ref().and_then(store_id_of);
        let active_number = match segments.last() {
            Some(s) if !torn && s.bytes < config.segment_max_bytes => s.number,
            Some(s) => s.number + 1,
            None => 1,
        };
        let primary = Primary {
            segments,
            active: None,
            active_number,
            last,
            last_checkpoint_seq,
            since_checkpoint: last_seq - last_checkpoint_seq,
            row_counts,
            recent,
            store_id: None,
            bound_store_id,
            poisoned: None,
            writes: 0,
            syncs: 0,
            fail_next_write: false,
        };
        Ok(Journal {
            config,
            primary: Mutex::new(primary),
            mirror: Mutex::new(()),
            mirror_last_seq: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Primary> {
        self.primary.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn config(&self) -> &JournalConfig {
        &self.config
    }

    /// Append the chunk's lines with one write and one `sync_data` on the primary (never the
    /// mirror). When 100 or more other lines follow the last checkpoint, a checkpoint line closes
    /// the same write. Returns one `Appended` per draft (the checkpoint is not listed).
    pub fn append(&self, drafts: &[EntryDraft]) -> Result<Vec<Appended>, JournalError> {
        if drafts.is_empty() {
            return Ok(Vec::new());
        }
        if drafts.iter().any(|d| d.kind == EntryKind::Checkpoint) {
            return Err(JournalError::WriteFailed("checkpoint lines are written by Journal::checkpoint".into()));
        }
        let mut p = self.lock();
        if let Some(reason) = &p.poisoned {
            return Err(JournalError::WriteFailed(reason.clone()));
        }
        let mut batch = Batch::new(&p);
        let mut appended = Vec::with_capacity(drafts.len());
        for draft in drafts {
            appended.push(batch.push(draft)?);
        }
        if p.since_checkpoint + drafts.len() as u64 >= self.config.checkpoint_every {
            let at_ms = drafts[drafts.len() - 1].at_ms;
            batch.push(&checkpoint_draft(batch.last_seq(), &p.row_counts, p.store_id.as_deref(), at_ms))?;
        }
        self.write_batch(&mut p, batch)?;
        Ok(appended)
    }

    /// Append one void line per named line (`key.of_seq`), carrying the voided line's save and
    /// operation ids when they are still in memory.
    pub fn append_void(&self, of: &[u64], ctx_actor: &str, at_ms: i64) -> Result<Vec<Appended>, JournalError> {
        if of.is_empty() {
            return Ok(Vec::new());
        }
        let mut p = self.lock();
        if let Some(reason) = &p.poisoned {
            return Err(JournalError::WriteFailed(reason.clone()));
        }
        let last_seq = p.last_seq();
        let mut batch = Batch::new(&p);
        let mut appended = Vec::with_capacity(of.len());
        for &seq in of {
            if seq == 0 || seq > last_seq {
                return Err(JournalError::WriteFailed(format!("void names line {seq}, which does not exist")));
            }
            let known = p.recent.iter().rev().find(|r| r.seq == seq);
            let draft = EntryDraft {
                kind: EntryKind::Void,
                key: Map::from_iter([("of_seq".to_string(), json!(seq))]),
                field: String::new(),
                rev: 0,
                after: Value::Null,
                save_id: known.map(|r| r.save_id.clone()).unwrap_or_else(|| NIL_SAVE_ID.into()),
                op_id: known.and_then(|r| r.op_id.clone()),
                actor: ctx_actor.to_owned(),
                actor_verified: known.map(|r| r.actor_verified).unwrap_or(false),
                at_ms,
            };
            appended.push(batch.push(&draft)?);
        }
        self.write_batch(&mut p, batch)?;
        Ok(appended)
    }

    /// Write a checkpoint line now (at shutdown, or on request) with the given row counts, then
    /// rewrite `sbj_status.json`.
    pub fn checkpoint(&self, rows: BTreeMap<String, u64>, at_ms: i64) -> Result<Appended, JournalError> {
        let mut p = self.lock();
        if let Some(reason) = &p.poisoned {
            return Err(JournalError::WriteFailed(reason.clone()));
        }
        p.row_counts = rows;
        let mut batch = Batch::new(&p);
        let appended = batch.push(&checkpoint_draft(p.last_seq(), &p.row_counts, p.store_id.as_deref(), at_ms))?;
        self.write_batch(&mut p, batch)?;
        let status = StatusFile { last_seq: appended.seq, last_sha: appended.sha256.clone(), last_checkpoint_seq: appended.seq };
        let _ = write_status_file(&self.config.primary_dir, &status);
        Ok(appended)
    }

    /// From now on every checkpoint (automatic or on request) carries `"store_id": store_id` in its
    /// `after` (VV-0364-TD-007). The journal does not write a line here.
    pub fn set_store_id(&self, store_id: &str) {
        self.lock().store_id = Some(store_id.to_owned());
    }

    /// The store id of the last checkpoint found at open or written since; `None` when that
    /// checkpoint carries none (written before WP-0364) or there is no checkpoint.
    pub fn bound_store_id(&self) -> Option<String> {
        self.lock().bound_store_id.clone()
    }

    /// Row counts the next automatic checkpoint records (`{"sb_item": n, "sb_note": n}`).
    pub fn set_row_counts(&self, rows: BTreeMap<String, u64>) {
        self.lock().row_counts = rows;
    }

    fn write_batch(&self, p: &mut Primary, batch: Batch) -> Result<(), JournalError> {
        let buf: Vec<u8> = batch.items.iter().flat_map(|e| e.bytes.iter().copied()).collect();
        let dir = &self.config.primary_dir;
        let active_len = p.segments.iter().find(|s| s.number == p.active_number).map(|s| s.bytes).unwrap_or(0);
        if active_len > 0 && active_len + buf.len() as u64 > self.config.segment_max_bytes {
            p.active = None;
            p.active_number += 1;
        }
        let number = p.active_number;
        if p.active.is_none() {
            let path = dir.join(segment_name(number));
            let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(|e| JournalError::WriteFailed(format!("open {}: {e}", segment_name(number))))?;
            if !p.segments.iter().any(|s| s.number == number) {
                p.segments.push(Segment { number, first_seq: None, bytes: 0 });
            }
            p.active = Some(file);
        }
        let start = p.segments.iter().find(|s| s.number == number).map(|s| s.bytes).unwrap_or(0);
        let mut file = p.active.take().expect("active segment");
        let inject = std::mem::take(&mut p.fail_next_write);
        let mut wrote = false;
        let result = (|| -> io::Result<()> {
            file.seek(SeekFrom::Start(start))?;
            if inject {
                file.write_all(&buf[..buf.len() / 2])?;
                return Err(io::Error::other("injected write failure"));
            }
            file.write_all(&buf)?;
            wrote = true;
            file.sync_data()
        })();
        if wrote {
            p.writes += 1;
        }
        if let Err(error) = result {
            // Take back only the bytes this call wrote, so the segment ends at its last line.
            match file.set_len(start).and_then(|_| file.sync_data()) {
                Ok(()) => p.active = Some(file),
                Err(undo) => p.poisoned = Some(format!("the safety copy could not be repaired after a failed write ({undo}); restart VoxVulgi")),
            }
            return Err(JournalError::WriteFailed(error.to_string()));
        }
        p.syncs += 1;
        p.active = Some(file);
        let segment = p.segments.iter_mut().find(|s| s.number == number).expect("segment");
        segment.bytes += buf.len() as u64;
        if segment.first_seq.is_none() {
            segment.first_seq = batch.items.first().map(|e| e.appended.seq);
        }
        for item in batch.items {
            if let Some(store_id) = item.checkpoint {
                p.last_checkpoint_seq = item.appended.seq;
                p.since_checkpoint = 0;
                p.bound_store_id = store_id;
            } else {
                p.since_checkpoint += 1;
            }
            p.recent.push_back(Recent { seq: item.appended.seq, save_id: item.save_id, op_id: item.op_id, actor_verified: item.actor_verified });
            if p.recent.len() > RECENT_LINES {
                p.recent.pop_front();
            }
            p.last = Some(item.appended);
        }
        Ok(())
    }

    /// Lines with seq above `seq`, oldest first, with their bytes; reads only the segments that
    /// hold them and checks their chain. More than `max_bytes` is TooLarge.
    ///
    /// WP-0360 D7: each segment is read backward from its end in [`TAIL_BLOCK`] steps and only the
    /// lines down to the first one with seq at or below `seq` are decoded, so the startup repair's
    /// tail of a few hundred lines costs a few hundred KiB, not the whole segment. A line
    /// that does not decode makes the read fall back to the forward scan of the segments, which
    /// reports the damaged line by its number as before.
    pub fn raw_lines_after(&self, seq: u64, max_bytes: u64) -> Result<Vec<(Vec<u8>, Line)>, JournalError> {
        let (segments, last_seq) = {
            let p = self.lock();
            (p.segments.clone(), p.last_seq())
        };
        let mut newest_first: Vec<(Vec<u8>, Line)> = Vec::new();
        let mut total = 0u64;
        'segments: for segment in segments.iter().rev() {
            if segment.bytes == 0 {
                continue;
            }
            let path = self.config.primary_dir.join(segment_name(segment.number));
            let mut pos = segment.bytes;
            // Bytes after `pos` that are not yet split into lines (the end of a line whose start
            // lies before `pos`).
            let mut rest: Vec<u8> = Vec::new();
            while pos > 0 {
                let start = pos.saturating_sub(TAIL_BLOCK);
                let mut block = read_range(&path, start, pos - start).map_err(|e| JournalError::Unavailable { dir: self.config.primary_dir.clone(), reason: e.to_string() })?;
                self.read_bytes.fetch_add(block.len() as u64, Ordering::Relaxed);
                block.extend_from_slice(&rest);
                let mut cut = block.len();
                loop {
                    let line_start = match block[..cut - 1].iter().rposition(|b| *b == b'\n') {
                        Some(i) => i + 1,
                        None if start == 0 => 0,
                        None => break,
                    };
                    let line_bytes = &block[line_start..cut];
                    let Ok(line) = decode_line(line_bytes) else {
                        return self.raw_lines_after_forward(&segments, last_seq, seq, max_bytes);
                    };
                    cut = line_start;
                    if line.seq <= seq {
                        break 'segments;
                    }
                    if line.seq <= last_seq {
                        total += line_bytes.len() as u64;
                        if total > max_bytes {
                            return Err(JournalError::TooLarge { bytes: total as usize });
                        }
                        newest_first.push((line_bytes.to_vec(), line));
                    }
                    if cut == 0 {
                        break;
                    }
                }
                block.truncate(cut);
                rest = block;
                pos = start;
            }
        }
        newest_first.reverse();
        let out = newest_first;
        if let Some((_, first)) = out.first() {
            if first.seq != seq + 1 {
                return Err(JournalError::ChainBroken { seq: seq + 1 });
            }
        }
        verify_chain(&out)?;
        Ok(out)
    }

    /// The forward scan of every segment that may hold lines above `seq` (from its byte 0), used
    /// when a line of the backward read does not decode: it names the damaged line's number.
    fn raw_lines_after_forward(&self, segments: &[Segment], last_seq: u64, seq: u64, max_bytes: u64) -> Result<Vec<(Vec<u8>, Line)>, JournalError> {
        let mut out = Vec::new();
        let mut total = 0u64;
        for (index, segment) in segments.iter().enumerate() {
            let next_first = segments[index + 1..].iter().find_map(|s| s.first_seq);
            if next_first.is_some_and(|first| first <= seq + 1) || segment.bytes == 0 {
                continue;
            }
            let name = segment_name(segment.number);
            let path = self.config.primary_dir.join(&name);
            let bytes = read_range(&path, 0, segment.bytes).map_err(|e| JournalError::Unavailable { dir: self.config.primary_dir.clone(), reason: e.to_string() })?;
            self.read_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            let (raw, _) = complete_lines(&bytes);
            for (i, line_bytes) in raw.iter().enumerate() {
                let line = decode_line(line_bytes).map_err(|e| corrupt_at(&name, i as u64 + 1, e))?;
                if line.seq <= seq || line.seq > last_seq {
                    continue;
                }
                total += line_bytes.len() as u64;
                if total > max_bytes {
                    return Err(JournalError::TooLarge { bytes: total as usize });
                }
                out.push((line_bytes.to_vec(), line));
            }
        }
        if let Some((_, first)) = out.first() {
            if first.seq != seq + 1 {
                return Err(JournalError::ChainBroken { seq: seq + 1 });
            }
        }
        verify_chain(&out)?;
        Ok(out)
    }

    /// Lines with seq above `seq` (see [`Journal::raw_lines_after`]).
    pub fn lines_after(&self, seq: u64, max_bytes: u64) -> Result<Vec<Line>, JournalError> {
        Ok(self.raw_lines_after(seq, max_bytes)?.into_iter().map(|(_, line)| line).collect())
    }

    pub fn last(&self) -> Option<Appended> {
        self.lock().last.clone()
    }

    pub fn last_checkpoint_seq(&self) -> u64 {
        self.lock().last_checkpoint_seq
    }

    pub fn status(&self) -> JournalStatus {
        let p = self.lock();
        JournalStatus {
            primary_dir: self.config.primary_dir.display().to_string(),
            mirror_dir: self.config.mirror_dir.display().to_string(),
            same_volume: same_volume(&self.config.primary_dir, &self.config.mirror_dir),
            last_seq: p.last_seq(),
            last_checkpoint_seq: p.last_checkpoint_seq,
            mirror_last_seq: self.mirror_last_seq.load(Ordering::SeqCst),
            segments: p.segments.len() as u64,
            bytes: p.segments.iter().map(|s| s.bytes).sum(),
        }
    }

    /// (writes, syncs) on the primary since open, and bytes read by tail reads; for tests and proofs.
    #[doc(hidden)]
    pub fn io_counts(&self) -> (u64, u64, u64) {
        let p = self.lock();
        (p.writes, p.syncs, self.read_bytes.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub(crate) fn fail_next_write(&self) {
        self.lock().fail_next_write = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{hidden, note, test_dir};

    fn config(dir: &Path) -> JournalConfig {
        JournalConfig::new(dir.join("primary"), dir.join("mirror"))
    }

    fn drafts(n: usize, prefix: &str) -> Vec<EntryDraft> {
        (0..n).map(|i| note(&format!("{prefix}{i}"), 1, &format!("note {i}"))).collect()
    }

    #[test]
    fn wp0359_append_one_sync_per_chunk() {
        let dir = test_dir("append");
        let journal = Journal::open(config(&dir)).unwrap();
        let appended = journal.append(&drafts(50, "a")).unwrap();
        assert_eq!(appended.iter().map(|a| a.seq).collect::<Vec<_>>(), (1..=50).collect::<Vec<_>>());
        assert_eq!(journal.io_counts().0, 1, "one write for the chunk");
        assert_eq!(journal.io_counts().1, 1, "one sync_data for the chunk");
        journal.append(&[hidden("b", 1, true)]).unwrap();
        assert_eq!(journal.io_counts(), (2, 2, 0));
        assert!(!dir.join("mirror").exists(), "append never touches the mirror");
        let bytes = fs::read(dir.join("primary").join(segment_name(1))).unwrap();
        let (raw, complete) = complete_lines(&bytes);
        assert_eq!((raw.len(), complete), (51, bytes.len()));
        assert_eq!(line_sha256(raw[50]), journal.last().unwrap().sha256);
        assert!(journal.append(&[]).unwrap().is_empty());
        assert_eq!(journal.io_counts().0, 2, "an empty chunk writes nothing");
    }

    #[test]
    fn wp0359_primary_failure_returns_error() {
        let dir = test_dir("failure");
        // a primary folder that cannot exist: its parent is a file
        fs::write(dir.join("blocker"), b"x").unwrap();
        let blocked = JournalConfig::new(dir.join("blocker").join("primary"), dir.join("mirror"));
        assert!(matches!(Journal::open(blocked), Err(JournalError::Unavailable { .. })));

        let journal = Journal::open(config(&dir)).unwrap();
        journal.append(&drafts(3, "a")).unwrap();
        let path = dir.join("primary").join(segment_name(1));
        let before = fs::read(&path).unwrap();
        journal.fail_next_write();
        let err = journal.append(&drafts(4, "b")).unwrap_err();
        assert!(matches!(err, JournalError::WriteFailed(_)));
        assert_eq!(voxvulgi_kernel::SbError::from(err).code, voxvulgi_kernel::ErrorCode::JournalFailed);
        assert_eq!(fs::read(&path).unwrap(), before, "the failed chunk's bytes were taken back");
        assert_eq!(journal.last().unwrap().seq, 3);
        let next = journal.append(&drafts(1, "c")).unwrap();
        assert_eq!(next[0].seq, 4, "no seq lost or repeated");
        assert_eq!(journal.lines_after(0, u64::MAX).unwrap().len(), 4);
    }

    #[test]
    fn wp0359_segment_roll_keeps_seq() {
        let dir = test_dir("roll");
        let mut cfg = config(&dir);
        cfg.segment_max_bytes = 2_000;
        cfg.checkpoint_every = 1_000_000;
        let journal = Journal::open(cfg).unwrap();
        for i in 0..40 {
            journal.append(&[note(&format!("i{i}"), 1, "some note text")]).unwrap();
        }
        journal.append(&drafts(5, "chunk")).unwrap();
        let status = journal.status();
        assert!(status.segments > 3, "rolled into {} segments", status.segments);
        for (number, path) in list_segments(&dir.join("primary")).unwrap() {
            let len = fs::metadata(&path).unwrap().len();
            assert!(len <= 2_000 || number == status.segments as u32, "{} is {len} bytes", path.display());
        }
        let lines = journal.lines_after(0, u64::MAX).unwrap();
        assert_eq!(lines.iter().map(|l| l.seq).collect::<Vec<_>>(), (1..=45).collect::<Vec<_>>());
        drop(journal);
        // reopen continues the chain across segments
        let mut cfg = config(&dir);
        cfg.segment_max_bytes = 2_000;
        let journal = Journal::open(cfg).unwrap();
        assert_eq!(journal.last().unwrap().seq, 45);
        assert_eq!(journal.append(&drafts(1, "after")).unwrap().len(), 1);
        assert_eq!(journal.lines_after(40, u64::MAX).unwrap().iter().map(|l| l.seq).collect::<Vec<_>>(), vec![41, 42, 43, 44, 45, 46]);
    }

    #[test]
    fn wp0359_checkpoint_every_100_and_on_request() {
        let dir = test_dir("checkpoint");
        let journal = Journal::open(config(&dir)).unwrap();
        journal.set_row_counts(BTreeMap::from([("sb_item".into(), 3), ("sb_note".into(), 7)]));
        for i in 0..250 {
            journal.append(&[note(&format!("n{i}"), 1, "x")]).unwrap();
        }
        let lines = journal.lines_after(0, u64::MAX).unwrap();
        let checkpoints: Vec<&Line> = lines.iter().filter(|l| l.kind == EntryKind::Checkpoint).collect();
        assert_eq!(checkpoints.iter().map(|l| l.seq).collect::<Vec<_>>(), vec![101, 202]);
        assert_eq!(checkpoints[0].after, json!({"last_seq": 100, "rows": {"sb_item": 3, "sb_note": 7}}));
        assert_eq!(checkpoints[0].save_id, NIL_SAVE_ID);
        assert_eq!(serde_json::Value::Object(checkpoints[0].key.clone()), json!({}));
        assert_eq!(journal.last_checkpoint_seq(), 202);
        assert_eq!(journal.last().unwrap().seq, 252);
        // on request (shutdown)
        let at = journal.checkpoint(BTreeMap::from([("sb_item".into(), 4), ("sb_note".into(), 9)]), 5).unwrap();
        assert_eq!(at.seq, 253);
        assert_eq!(journal.last_checkpoint_seq(), 253);
        let status = crate::status::read_status_file(&dir.join("primary")).unwrap();
        assert_eq!((status.last_seq, status.last_checkpoint_seq), (253, 253));
        drop(journal);
        let journal = Journal::open(config(&dir)).unwrap();
        assert_eq!(journal.last_checkpoint_seq(), 253, "found again on open");
        // 99 more lines: no checkpoint; the 100th brings one
        for i in 0..99 {
            journal.append(&[note(&format!("m{i}"), 1, "x")]).unwrap();
        }
        assert_eq!(journal.last_checkpoint_seq(), 253);
        journal.append(&[note("m99", 1, "x")]).unwrap();
        assert_eq!(journal.last_checkpoint_seq(), 354);
        assert_eq!(journal.lines_after(353, u64::MAX).unwrap()[0].after["rows"], json!({"sb_item": 4, "sb_note": 9}));
    }

    #[test]
    fn wp0359_lines_after_checkpoint_reads_tail_only() {
        let dir = test_dir("tail");
        let mut cfg = config(&dir);
        cfg.segment_max_bytes = 8_000;
        cfg.checkpoint_every = 30;
        let journal = Journal::open(cfg).unwrap();
        for i in 0..200 {
            journal.append(&[note(&format!("t{i}"), 1, "tail text")]).unwrap();
        }
        let total = journal.status().bytes;
        let checkpoint = journal.last_checkpoint_seq();
        assert!(checkpoint > 150);
        let before = journal.io_counts().2;
        let tail = journal.lines_after(checkpoint, u64::MAX).unwrap();
        let read = journal.io_counts().2 - before;
        assert_eq!(tail.first().unwrap().seq, checkpoint + 1);
        assert_eq!(tail.last().unwrap().seq, journal.last().unwrap().seq);
        assert!(read * 4 < total, "read {read} of {total} bytes");
        assert!(matches!(journal.lines_after(0, 1_000), Err(JournalError::TooLarge { .. })));
        assert!(journal.lines_after(journal.last().unwrap().seq, 10).unwrap().is_empty());
    }

    #[test]
    fn wp0359_void_lines_and_torn_tail() {
        let dir = test_dir("void");
        let journal = Journal::open(config(&dir)).unwrap();
        let appended = journal.append(&drafts(2, "v")).unwrap();
        let voids = journal.append_void(&[appended[0].seq, appended[1].seq], "operator", 9).unwrap();
        assert_eq!(voids.iter().map(|a| a.seq).collect::<Vec<_>>(), vec![3, 4]);
        let lines = journal.lines_after(2, u64::MAX).unwrap();
        assert_eq!(lines[0].kind, EntryKind::Void);
        assert_eq!(serde_json::Value::Object(lines[0].key.clone()), json!({"of_seq": 1}));
        assert_eq!(lines[0].save_id, crate::test_support::SAVE);
        assert_eq!(lines[0].op_id.as_deref(), Some(crate::test_support::OP));
        assert_eq!((lines[0].field.as_str(), &lines[0].after), ("", &Value::Null));
        assert!(journal.append_void(&[99], "operator", 9).is_err());
        drop(journal);
        // a crash mid-write leaves a fragment: it stays, new lines go to the next segment
        let path = dir.join("primary").join(segment_name(1));
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(br#"{"actor":"oper"#).unwrap();
        drop(file);
        let journal = Journal::open(config(&dir)).unwrap();
        assert_eq!(journal.last().unwrap().seq, 4);
        journal.append(&drafts(1, "w")).unwrap();
        assert!(dir.join("primary").join(segment_name(2)).exists());
        assert!(fs::read(&path).unwrap().ends_with(br#"{"actor":"oper"#), "the fragment is left in place");
        assert_eq!(journal.lines_after(0, u64::MAX).unwrap().len(), 5);
    }

    #[test]
    fn wp0364_checkpoint_carries_store_id() {
        let dir = test_dir("store_id");
        let mut cfg = config(&dir);
        cfg.checkpoint_every = 10;
        let journal = Journal::open(cfg).unwrap();
        assert_eq!(journal.bound_store_id(), None, "a fresh journal is bound to nothing");
        // before set_store_id: the WP-0359 checkpoint shape
        journal.append(&drafts(10, "a")).unwrap();
        let first = journal.lines_after(10, u64::MAX).unwrap();
        assert_eq!(first[0].kind, EntryKind::Checkpoint);
        assert_eq!(first[0].after, json!({"last_seq": 10, "rows": {"sb_item": 0, "sb_note": 0}}));
        assert_eq!(journal.bound_store_id(), None);
        // set_store_id writes nothing by itself
        let store = "7a0c6b9e-3f1d-4e2a-9b8c-1d2e3f405162";
        let last = journal.last().unwrap().seq;
        journal.set_store_id(store);
        assert_eq!(journal.last().unwrap().seq, last);
        assert_eq!(journal.bound_store_id(), None, "bound only once a checkpoint names the store");
        // automatic checkpoint
        journal.append(&drafts(10, "b")).unwrap();
        let auto = journal.lines_after(journal.last_checkpoint_seq() - 1, u64::MAX).unwrap();
        assert_eq!(auto[0].kind, EntryKind::Checkpoint);
        assert_eq!(auto[0].after, json!({"last_seq": 21, "rows": {"sb_item": 0, "sb_note": 0}, "store_id": store}));
        assert_eq!(journal.bound_store_id().as_deref(), Some(store));
        // on request (shutdown); seq, chain and kinds unchanged
        let at = journal.checkpoint(BTreeMap::from([("sb_item".into(), 2), ("sb_note".into(), 3)]), 7).unwrap();
        let line = journal.lines_after(at.seq - 1, u64::MAX).unwrap().remove(0);
        assert_eq!(line.after["store_id"], json!(store));
        assert_eq!(line.after["last_seq"], json!(at.seq - 1));
        verify_chain(&journal.raw_lines_after(0, u64::MAX).unwrap()).unwrap();
        drop(journal);
        // found again at open, from the last checkpoint in the segments
        let journal = Journal::open(config(&dir)).unwrap();
        assert_eq!(journal.bound_store_id().as_deref(), Some(store));
        // a checkpoint without a store id (another process that never set one) unbinds
        journal.checkpoint(BTreeMap::new(), 8).unwrap();
        assert_eq!(journal.bound_store_id(), None);
    }

    #[test]
    fn wp0359_names_are_opaque() {
        let dir = test_dir("names");
        let mut cfg = config(&dir);
        cfg.segment_max_bytes = 3_000;
        let journal = Journal::open(cfg).unwrap();
        let mut person = note("item1", 1, "Mina at Seoul 2026-12-03");
        person.key.insert("media_path".into(), json!("Mina/2026-12-03 Seoul fan event.jpg"));
        for _ in 0..20 {
            journal.append(&[person.clone()]).unwrap();
        }
        journal.checkpoint(BTreeMap::new(), 1).unwrap();
        journal.mirror_catch_up(std::time::Duration::from_secs(5)).unwrap();
        for folder in ["primary", "mirror"] {
            for entry in fs::read_dir(dir.join(folder)).unwrap() {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                assert!(segment_number(&name).is_some() || name == crate::STATUS_FILE, "{folder}/{name}");
            }
        }
        assert!(segment_number("sbj_00000001.jsonl").is_some());
        for bad in ["sbj_1.jsonl", "sbj_0000000a.jsonl", "Mina_00000001.jsonl", "sbj_00000001.json"] {
            assert!(segment_number(bad).is_none(), "{bad}");
        }
    }
    /// The segment size before WP-0360 D8; the D7 test keeps it to read a segment of that size.
    const LEGACY_SEGMENT_BYTES: u64 = 67_108_864;

    /// One canonical note line as `encode_line` writes it (checked against it in the test), made
    /// by formatting so a 64 MiB segment is written in seconds in a debug build.
    fn big_line(seq: u64, prev: &str, text: &str) -> Vec<u8> {
        use crate::test_support::{OP, SAVE};
        let mut line = format!(
            r#"{{"actor":"operator","actor_verified":true,"after":"{text}","at_ms":1764000000000,"field":"text","key":{{"hash":null,"item_id":"big{seq}","media_id":null,"media_path":null,"service":null}},"kind":"note.text","op_id":"{OP}","prev":"{prev}","rev":1,"save_id":"{SAVE}","seq":{seq},"v":1}}"#
        )
        .into_bytes();
        line.push(b'\n');
        line
    }

    #[test]
    fn wp0360_d7_tail_read_of_64_mib_segment() {
        // A single segment of about 63 MiB (the size the WP-0360 bulk runs left: 106,536 to
        // 112,968 lines, 61 to 65 MB), then appends through the journal with its checkpoints.
        let dir = test_dir("d7_tail");
        let primary = dir.join("primary");
        fs::create_dir_all(&primary).unwrap();
        let text = "t".repeat(420);
        assert_eq!(big_line(1, ZERO_PREV, &text), encode_line(1, ZERO_PREV, &note("big1", 1, &text)).unwrap(), "the template is the canonical line");
        let target = LEGACY_SEGMENT_BYTES - 1_048_576;
        let mut bytes: Vec<u8> = Vec::with_capacity(target as usize + 4_096);
        let mut prev = ZERO_PREV.to_string();
        let mut seq = 0u64;
        while (bytes.len() as u64) < target {
            seq += 1;
            let line = big_line(seq, &prev, &text);
            prev = line_sha256(&line);
            bytes.extend_from_slice(&line);
        }
        fs::write(primary.join(segment_name(1)), &bytes).unwrap();
        // the journal as builds before WP-0360 D8 kept it: the 64 MiB segment stays active
        let mut legacy = config(&dir);
        legacy.segment_max_bytes = LEGACY_SEGMENT_BYTES;
        let started = std::time::Instant::now();
        let journal = Journal::open(legacy).unwrap();
        let open_ms = started.elapsed().as_millis();
        assert_eq!(journal.last().unwrap().seq, seq);
        // the repair's tail after appends: checkpoints come every 100 lines
        for chunk in 0..7 {
            journal.append(&(0..50).map(|i| note(&format!("tail{chunk}_{i}"), 1, "tail text")).collect::<Vec<_>>()).unwrap();
        }
        let status = journal.status();
        assert_eq!(status.segments, 1, "one segment");
        assert!(status.bytes > 62 * 1_048_576 && status.bytes < LEGACY_SEGMENT_BYTES, "{} bytes", status.bytes);
        let last = journal.last().unwrap().seq;
        let from = journal.last_checkpoint_seq().saturating_sub(202);
        assert!(last - from >= 200 && last - from <= 400, "tail of {} lines", last - from);
        let before = journal.io_counts().2;
        let started = std::time::Instant::now();
        let tail = journal.lines_after(from, 64 * 1_048_576).unwrap();
        let tail_ms = started.elapsed().as_millis();
        let read = journal.io_counts().2 - before;
        assert_eq!(tail.first().unwrap().seq, from + 1);
        assert_eq!(tail.last().unwrap().seq, last);
        assert_eq!(tail.len() as u64, last - from);
        assert!(read <= 4 * 1_048_576, "the tail read {read} bytes");
        assert!(tail_ms < 200, "the tail read took {tail_ms} ms");
        // the same lines as the forward scan of the whole segment (the WP-0359 read)
        let segments = journal.lock().segments.clone();
        let started = std::time::Instant::now();
        let forward = journal.raw_lines_after_forward(&segments, last, from, 64 * 1_048_576).unwrap();
        let forward_ms = started.elapsed().as_millis();
        let raw = journal.raw_lines_after(from, 64 * 1_048_576).unwrap();
        assert_eq!(raw, forward);
        // deeper reads cost what they read: 5,000 lines, then everything
        let before = journal.io_counts().2;
        let deep = journal.raw_lines_after(last - 5_000, 64 * 1_048_576).unwrap();
        let deep_read = journal.io_counts().2 - before;
        assert_eq!(deep, journal.raw_lines_after_forward(&segments, last, last - 5_000, 64 * 1_048_576).unwrap());
        assert!(deep_read < 8 * 1_048_576, "5,000 lines read {deep_read} bytes");
        let all = journal.raw_lines_after(0, u64::MAX).unwrap();
        assert_eq!(all.len() as u64, last);
        assert!(matches!(journal.lines_after(0, 1_048_576), Err(JournalError::TooLarge { .. })));
        assert!(journal.lines_after(last, 10).unwrap().is_empty());
        println!("d7: segment {} bytes, {} lines; open {open_ms} ms; tail of {} lines read {read} bytes in {tail_ms} ms; forward scan {forward_ms} ms; 5,000 lines read {deep_read} bytes", status.bytes, last, tail.len());
    }

    #[test]
    fn wp0360_d7_damaged_tail_line_named_as_before() {
        // A line in the tail that does not decode: the backward read falls back to the forward
        // scan, which names the segment and line number; a changed line that still decodes breaks
        // the chain.
        let dir = test_dir("d7_damage");
        let mut cfg = config(&dir);
        cfg.segment_max_bytes = 6_000;
        cfg.checkpoint_every = 1_000;
        let journal = Journal::open(cfg).unwrap();
        for i in 0..60 {
            journal.append(&[note(&format!("d{i}"), 1, "damage text")]).unwrap();
        }
        let segments = journal.lock().segments.clone();
        assert!(segments.len() > 3);
        let lastseg = segments.last().unwrap().clone();
        let path = dir.join("primary").join(segment_name(lastseg.number));
        let original = fs::read(&path).unwrap();
        let (raw, _) = complete_lines(&original);
        assert!(raw.len() >= 3);
        let k = raw.len() - 3; // the third line from the end of the last segment
        let line_end: usize = raw[..=k].iter().map(|l| l.len()).sum();
        // its "v":1 becomes "v":2 (same length; the line no longer decodes)
        let mut damaged = original.clone();
        let offset = line_end - 7;
        assert_eq!(&damaged[offset..offset + 7], b"\"v\":1}\n");
        damaged[offset + 4] = b'2';
        fs::write(&path, &damaged).unwrap();
        let last = journal.last().unwrap().seq;
        let name = segment_name(lastseg.number);
        match journal.lines_after(last - 5, u64::MAX) {
            Err(JournalError::Corrupt { segment, line, .. }) => assert_eq!((segment, line), (name.clone(), k as u64 + 1)),
            other => panic!("{other:?}"),
        }
        // a damaged line older than the tail is not read
        assert_eq!(journal.lines_after(last - 1, u64::MAX).unwrap().len(), 1, "the stop line is the second from the end");
        // a line that decodes but differs: the next line's prev no longer matches
        let mut changed = original.clone();
        let line_start = line_end - raw[k].len();
        let text_at = line_start + raw[k].windows(11).position(|w| w == b"damage text").unwrap();
        changed[text_at] = b'D';
        fs::write(&path, &changed).unwrap();
        assert!(matches!(journal.lines_after(last - 5, u64::MAX), Err(JournalError::ChainBroken { .. })));
        fs::write(&path, &original).unwrap();
        assert_eq!(journal.lines_after(last - 5, u64::MAX).unwrap().len(), 5);
    }

    /// A segment file of canonical note lines from seq 1 up to at least `target` bytes; returns
    /// the last seq.
    fn write_big_segment(path: &Path, target: u64) -> u64 {
        let text = "t".repeat(420);
        let mut bytes: Vec<u8> = Vec::with_capacity(target as usize + 4_096);
        let mut prev = ZERO_PREV.to_string();
        let mut seq = 0u64;
        while (bytes.len() as u64) < target {
            seq += 1;
            let line = big_line(seq, &prev, &text);
            prev = line_sha256(&line);
            bytes.extend_from_slice(&line);
        }
        fs::write(path, &bytes).unwrap();
        seq
    }

    /// Line `k` (0-based) of a segment file: its "v":1 becomes "v":2 (same length; it no longer
    /// decodes). Returns the original bytes.
    fn damage_line(path: &Path, k: usize) -> Vec<u8> {
        let original = fs::read(path).unwrap();
        let (raw, _) = complete_lines(&original);
        let end: usize = raw[..=k].iter().map(|l| l.len()).sum();
        let mut damaged = original.clone();
        assert_eq!(&damaged[end - 7..end], b"\"v\":1}\n");
        damaged[end - 3] = b'2';
        fs::write(path, &damaged).unwrap();
        original
    }

    #[test]
    fn wp0360_d8_segment_size_8_mib() {
        assert_eq!(SEGMENT_MAX_BYTES, 8_388_608);
        let cfg = JournalConfig::new(PathBuf::from("p"), PathBuf::from("m"));
        assert_eq!((cfg.segment_max_bytes, cfg.checkpoint_every), (8_388_608, 100));
        // Journal::open on a last segment of just under 8 MiB (the largest it gets now)
        let dir = test_dir("d8_open_8mib");
        let primary = dir.join("primary");
        fs::create_dir_all(&primary).unwrap();
        let last = write_big_segment(&primary.join(segment_name(1)), SEGMENT_MAX_BYTES - 4_096);
        let started = std::time::Instant::now();
        let journal = Journal::open(config(&dir)).unwrap();
        let open_ms = started.elapsed().as_millis();
        assert_eq!(journal.last().unwrap().seq, last);
        let status = journal.status();
        assert_eq!(status.segments, 1);
        // the next chunk would pass 8 MiB: it starts segment 2
        journal.append(&(0..10).map(|i| note(&format!("n{i}"), 1, &"x".repeat(1_000))).collect::<Vec<_>>()).unwrap();
        assert_eq!(journal.status().segments, 2);
        assert_eq!(fs::metadata(primary.join(segment_name(1))).unwrap().len(), status.bytes, "segment 1 is closed as it was");
        println!("d8: open of an 8 MiB last segment ({} bytes, {last} lines) took {open_ms} ms", status.bytes);
    }

    #[test]
    fn wp0360_d8_legacy_64_mib_segment_rolls_at_next_chunk() {
        // A last segment of about 63 MiB written by a build before D8.
        let dir = test_dir("d8_legacy");
        let primary = dir.join("primary");
        fs::create_dir_all(&primary).unwrap();
        let legacy_path = primary.join(segment_name(1));
        let legacy_last = write_big_segment(&legacy_path, LEGACY_SEGMENT_BYTES - 1_048_576);
        let legacy_len = fs::metadata(&legacy_path).unwrap().len();
        let started = std::time::Instant::now();
        let journal = Journal::open(config(&dir)).unwrap();
        let legacy_open_ms = started.elapsed().as_millis();
        assert_eq!((journal.last().unwrap().seq, journal.status().segments), (legacy_last, 1));
        // the next appended chunk goes to segment 2; segment 1 is not written again
        let chunk: Vec<EntryDraft> = (0..20).map(|i| note(&format!("after{i}"), 1, "after the roll")).collect();
        let appended = journal.append(&chunk).unwrap();
        assert_eq!(appended[0].seq, legacy_last + 1);
        let status = journal.status();
        assert_eq!(status.segments, 2);
        assert_eq!(fs::metadata(&legacy_path).unwrap().len(), legacy_len, "the 64 MiB segment is closed");
        let second = primary.join(segment_name(2));
        let (lines, _) = {
            let bytes = fs::read(&second).unwrap();
            let (raw, used) = complete_lines(&bytes);
            (raw.iter().map(|b| decode_line(b).unwrap()).collect::<Vec<_>>(), used)
        };
        assert_eq!(lines.first().unwrap().seq, legacy_last + 1, "segment 2 starts with the chunk");
        assert!(lines.iter().any(|l| l.kind == EntryKind::Checkpoint), "the chunk closes with its checkpoint");
        // the chain runs across the two segments
        let across = journal.raw_lines_after(legacy_last - 3, u64::MAX).unwrap();
        assert_eq!(across.first().unwrap().1.seq, legacy_last - 2);
        assert_eq!(across.last().unwrap().1.seq, journal.last().unwrap().seq);
        // a second chunk stays in segment 2
        journal.append(&chunk).unwrap();
        assert_eq!(journal.status().segments, 2);
        let last = journal.last().unwrap().seq;
        drop(journal);

        // Open now checks only the last segment: a line in the middle of segment 1 that does not
        // decode is not read (only segment 1's first and last lines are), and open is quick.
        let original_legacy = damage_line(&legacy_path, (legacy_last / 2) as usize);
        let started = std::time::Instant::now();
        let reopened = Journal::open(config(&dir)).unwrap();
        let reopen_ms = started.elapsed().as_millis();
        assert_eq!(reopened.last().unwrap().seq, last);
        assert!(reopened.last_checkpoint_seq() > legacy_last, "the checkpoint is found in segment 2");
        assert!(reopen_ms < 2_000, "open of the small last segment took {reopen_ms} ms");
        drop(reopened);
        fs::write(&legacy_path, &original_legacy).unwrap();
        // a damaged line in segment 2 is found by open, named by segment and line
        let original_second = damage_line(&second, 3);
        match Journal::open(config(&dir)) {
            Err(JournalError::Corrupt { segment, line, .. }) => assert_eq!((segment, line), (segment_name(2), 4)),
            Ok(_) => panic!("open read past a damaged line of the last segment"),
            Err(other) => panic!("{other:?}"),
        }
        fs::write(&second, &original_second).unwrap();
        // the chain link between segments is still checked: segment 2's first line must follow
        // segment 1's last line
        let original_tail = fs::read(&legacy_path).unwrap();
        let mut changed = original_tail.clone();
        let at = original_tail.windows(5).rposition(|w| w == b"ttttt").unwrap();
        changed[at] = b'T';
        fs::write(&legacy_path, &changed).unwrap();
        assert!(matches!(Journal::open(config(&dir)), Err(JournalError::ChainBroken { .. })));
        fs::write(&legacy_path, &original_tail).unwrap();
        assert_eq!(Journal::open(config(&dir)).unwrap().last().unwrap().seq, last);
        println!("d8: open with a 64 MiB last segment ({legacy_len} bytes, {legacy_last} lines) took {legacy_open_ms} ms; after the roll open took {reopen_ms} ms");
    }
}
