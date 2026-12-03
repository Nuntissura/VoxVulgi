//! The read-only source reader of restore and `vv` (WP-0364, VV-0364-TD-009; decisions
//! restore-source and restore-damage).
//!
//! A source is a folder of `sbj_<8 digits>.jsonl` segments (a primary, a mirror or any copy). Pass 1
//! ([`check_source`]) reads every segment in number order and checks every line; pass 2
//! ([`fold_source`]) visits the good lines again. Both only list the folder, read file sizes and
//! open segments with `File::open` (read sharing on Windows, so a live writer is not blocked); they
//! never create, write, rename or lock a file and never read `sbj_status.json` (a mirror's status
//! file can lag): checkpoints and the bound store id come from the segments.
//!
//! Reading stops at the first damage and never skips a damaged line: a line that is not its own
//! RFC 8785 form (a changed byte, a duplicate key, an unknown field), a seq gap or swapped line, a
//! chain break, a missing segment number or a void naming a line that is not before it. A changed
//! byte that keeps a line canonical shows as a chain break at the next line; the damage is then
//! reported at the changed line itself (the earlier of the two), so nothing after it is used. An
//! incomplete last line without `\n` at the end of a segment (a crash during an append, which the
//! journal leaves in place) was never written: it is `torn_tail`, not damage.

use crate::file::{complete_lines, list_segments, segment_name, store_id_of};
use crate::line::{decode_line, line_sha256, Line, ZERO_PREV};
use crate::JournalError;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use voxvulgi_kernel::EntryKind;

/// Where reading stopped: the segment file, the 1-based line in it and the seq the line holds or
/// should hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Damage {
    pub segment: String,
    pub line_in_segment: u64,
    pub seq: u64,
    pub reason: String,
}

/// Pass 1's answer. `lines`, `lines_per_kind`, `head_sha` and `voided` cover the good lines only
/// (seq 1 to `last_good_seq`); `segments` and `bytes` count every segment file.
#[derive(Debug, Clone, Serialize)]
pub struct SourceSummary {
    pub segments: u64,
    pub bytes: u64,
    pub lines: u64,
    pub last_good_seq: u64,
    pub head_sha: String,
    pub damage: Option<Damage>,
    pub torn_tail: bool,
    pub bound_store_id: Option<String>,
    pub lines_per_kind: BTreeMap<String, u64>,
    pub voided: BTreeSet<u64>,
}

fn unavailable(dir: &Path, error: impl std::fmt::Display) -> JournalError {
    JournalError::Unavailable { dir: dir.to_path_buf(), reason: error.to_string() }
}

/// The segment files of `dir` in number order, with their sizes. Only names of the form
/// `sbj_<8 digits>.jsonl` are taken; everything else (including `sbj_status.json`) is ignored.
fn segments(dir: &Path) -> Result<Vec<(u32, PathBuf, u64)>, JournalError> {
    if !dir.is_dir() {
        return Err(unavailable(dir, "not a folder"));
    }
    let mut out = Vec::new();
    for (number, path) in list_segments(dir).map_err(|e| unavailable(dir, e))? {
        let len = std::fs::metadata(&path).map_err(|e| unavailable(dir, e))?.len();
        out.push((number, path, len));
    }
    Ok(out)
}

/// Read a whole segment through `File::open` (read only, shared).
fn read_segment(dir: &Path, path: &Path) -> Result<Vec<u8>, JournalError> {
    let mut file = File::open(path).map_err(|e| unavailable(dir, e))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| unavailable(dir, e))?;
    Ok(bytes)
}

struct Seen {
    segment: String,
    line_in_segment: u64,
    seq: u64,
    sha: String,
}

/// Pass 1: check every line of the source folder (read only), stopping at the first damage.
/// More than `max_bytes` of segments is refused before any segment is read.
pub fn check_source(dir: &Path, max_bytes: u64) -> Result<SourceSummary, JournalError> {
    let files = segments(dir)?;
    let total: u64 = files.iter().map(|(_, _, len)| len).sum();
    if total > max_bytes {
        return Err(JournalError::TooLarge { bytes: usize::try_from(total).unwrap_or(usize::MAX) });
    }
    let mut summary = SourceSummary {
        segments: files.len() as u64,
        bytes: total,
        lines: 0,
        last_good_seq: 0,
        head_sha: ZERO_PREV.to_owned(),
        damage: None,
        torn_tail: false,
        bound_store_id: None,
        lines_per_kind: BTreeMap::new(),
        voided: BTreeSet::new(),
    };
    // Per good line: its kind and, for void lines, the seq it voids (undone when the damage is
    // moved back to an earlier line).
    let mut good: Vec<(EntryKind, Option<u64>, Option<Option<String>>)> = Vec::new();
    let mut previous: Option<Seen> = None;
    let mut expected_number = 1u32;
    'files: for (number, path, _) in &files {
        let name = segment_name(*number);
        if *number != expected_number {
            summary.damage = Some(Damage {
                segment: segment_name(expected_number),
                line_in_segment: 0,
                seq: previous.as_ref().map(|p| p.seq).unwrap_or(0) + 1,
                reason: format!("segment {} is missing", segment_name(expected_number)),
            });
            break;
        }
        expected_number += 1;
        let bytes = read_segment(dir, path)?;
        let (raw, complete) = complete_lines(&bytes);
        if complete < bytes.len() {
            summary.torn_tail = true;
        }
        for (index, line_bytes) in raw.iter().enumerate() {
            let line_in_segment = index as u64 + 1;
            let expected_seq = previous.as_ref().map(|p| p.seq).unwrap_or(0) + 1;
            let here = |reason: String, seq: u64| Damage { segment: name.clone(), line_in_segment, seq, reason };
            let line = match decode_line(line_bytes) {
                Ok(line) => line,
                Err(error) => {
                    summary.damage = Some(here(format!("not a canonical journal line ({error})"), expected_seq));
                    break 'files;
                }
            };
            if line.seq != expected_seq {
                summary.damage = Some(here(format!("seq {} where {expected_seq} was expected (a missing, swapped or repeated line)", line.seq), expected_seq));
                break 'files;
            }
            let wanted_prev = previous.as_ref().map(|p| p.sha.clone()).unwrap_or_else(|| ZERO_PREV.to_owned());
            if line.prev != wanted_prev {
                // The previous line's bytes are not what this line chained to: the previous line
                // changed (or this line's prev did). Report the earlier line; use nothing from it on.
                summary.damage = Some(match previous.take() {
                    Some(p) => {
                        good.pop();
                        Damage {
                            segment: p.segment,
                            line_in_segment: p.line_in_segment,
                            seq: p.seq,
                            reason: format!("line {} does not match the chain hash in line {} (changed bytes)", p.seq, line.seq),
                        }
                    }
                    None => here("the first line does not start the chain".into(), line.seq),
                });
                break 'files;
            }
            let voids = if line.kind == EntryKind::Void {
                match line.key.get("of_seq").and_then(Value::as_u64) {
                    Some(of) if of >= 1 && of < line.seq => Some(of),
                    _ => {
                        summary.damage = Some(here("a void line that names no earlier line".into(), line.seq));
                        break 'files;
                    }
                }
            } else {
                None
            };
            let checkpoint = (line.kind == EntryKind::Checkpoint).then(|| store_id_of(&line));
            good.push((line.kind, voids, checkpoint));
            previous = Some(Seen { segment: name.clone(), line_in_segment, seq: line.seq, sha: line_sha256(line_bytes) });
        }
    }
    // The good prefix is `good`; its head is the last good line.
    summary.lines = good.len() as u64;
    summary.last_good_seq = good.len() as u64;
    for (kind, voids, checkpoint) in &good {
        *summary.lines_per_kind.entry(kind.as_str().to_owned()).or_default() += 1;
        if let Some(of) = voids {
            summary.voided.insert(*of);
        }
        if let Some(store_id) = checkpoint {
            summary.bound_store_id = store_id.clone();
        }
    }
    summary.head_sha = match &previous {
        Some(p) if p.seq == summary.last_good_seq => p.sha.clone(),
        _ if summary.last_good_seq == 0 => ZERO_PREV.to_owned(),
        // The damage was moved back one line: the head is the line before it, read again below.
        _ => head_of(dir, &files, summary.last_good_seq)?,
    };
    Ok(summary)
}

/// The SHA-256 of line `seq` (read again; only used when the damage was moved back one line).
fn head_of(dir: &Path, files: &[(u32, PathBuf, u64)], seq: u64) -> Result<String, JournalError> {
    let mut head = None;
    walk(dir, files, seq, &mut |bytes, line| {
        if line.seq == seq {
            head = Some(line_sha256(bytes));
        }
        Ok(())
    })?;
    head.ok_or(JournalError::ChainBroken { seq })
}

/// Visit lines 1 to `last_seq` in order with their bytes, checking seq and chain again (the folder
/// may have changed between passes; a live writer only appends after `last_seq`).
fn walk(dir: &Path, files: &[(u32, PathBuf, u64)], last_seq: u64, visit: &mut dyn FnMut(&[u8], &Line) -> Result<(), JournalError>) -> Result<String, JournalError> {
    let mut seq = 0u64;
    let mut prev = ZERO_PREV.to_owned();
    for (number, path, _) in files {
        if seq >= last_seq {
            break;
        }
        let bytes = read_segment(dir, path)?;
        let (raw, _) = complete_lines(&bytes);
        for (index, line_bytes) in raw.iter().enumerate() {
            if seq >= last_seq {
                break;
            }
            let line = decode_line(line_bytes).map_err(|e| JournalError::Corrupt {
                segment: segment_name(*number),
                line: index as u64 + 1,
                reason: format!("changed since the check: {e}"),
            })?;
            if line.seq != seq + 1 || line.prev != prev {
                return Err(JournalError::ChainBroken { seq: seq + 1 });
            }
            visit(line_bytes, &line)?;
            seq = line.seq;
            prev = line_sha256(line_bytes);
        }
    }
    if seq != last_seq {
        return Err(JournalError::ChainBroken { seq: seq + 1 });
    }
    Ok(prev)
}

/// Pass 2: visit the value, repair and checkpoint lines from seq 1 to `summary.last_good_seq`,
/// skipping void lines and the lines they void. Read only; fails when the folder's good lines
/// changed after [`check_source`].
pub fn fold_source(dir: &Path, summary: &SourceSummary, visit: &mut dyn FnMut(&Line)) -> Result<(), JournalError> {
    let files = segments(dir)?;
    let head = walk(dir, &files, summary.last_good_seq, &mut |_, line| {
        if line.kind != EntryKind::Void && !summary.voided.contains(&line.seq) {
            visit(line);
        }
        Ok(())
    })?;
    if head != summary.head_sha {
        return Err(JournalError::ChainBroken { seq: summary.last_good_seq });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::JournalConfig;
    use crate::test_support::{hidden, note, test_dir};
    use crate::{fold, Journal};
    use serde_json::json;
    use std::collections::BTreeMap as Map;
    use std::fs;
    use std::time::{Duration, SystemTime};

    const STORE: &str = "7a0c6b9e-3f1d-4e2a-9b8c-1d2e3f405162";

    /// A journal with notes, hides, voids, checkpoints (one with the store id) over several segments.
    fn source(name: &str, segment_max_bytes: u64) -> PathBuf {
        let dir = test_dir(name);
        let mut cfg = JournalConfig::new(dir.join("primary"), dir.join("mirror"));
        cfg.segment_max_bytes = segment_max_bytes;
        cfg.checkpoint_every = 25;
        let journal = Journal::open(cfg).unwrap();
        journal.set_store_id(STORE);
        for i in 0..60u64 {
            let appended = journal.append(&[note(&format!("i{}", i % 7), i + 1, &format!("text {i}")), hidden(&format!("i{}", i % 5), i + 1, i % 2 == 0)]).unwrap();
            if i % 9 == 0 {
                journal.append_void(&[appended[0].seq], "operator", 1).unwrap();
            }
        }
        journal.checkpoint(Map::new(), 2).unwrap();
        dir.join("primary")
    }

    fn listing(dir: &Path) -> Vec<(String, u64, SystemTime)> {
        let mut out: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| {
                let m = e.metadata().unwrap();
                (e.file_name().to_string_lossy().into_owned(), m.len(), m.modified().unwrap())
            })
            .collect();
        out.sort();
        out
    }

    fn all_lines(dir: &Path) -> Vec<Line> {
        let mut out = Vec::new();
        for (_, path) in list_segments(dir).unwrap() {
            let bytes = fs::read(path).unwrap();
            out.extend(complete_lines(&bytes).0.iter().map(|b| decode_line(b).unwrap()));
        }
        out
    }

    /// A copy of a source folder in a new test folder (the original is never edited).
    fn copy(dir: &Path, name: &str) -> PathBuf {
        let to = test_dir(name);
        for entry in fs::read_dir(dir).unwrap().flatten() {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
        to
    }

    /// Replace line `seq` (found in the copy's segments) by `f(bytes)`.
    fn edit_line(dir: &Path, seq: u64, f: impl Fn(&[u8]) -> Vec<u8>) {
        for (_, path) in list_segments(dir).unwrap() {
            let bytes = fs::read(&path).unwrap();
            let (raw, complete) = complete_lines(&bytes);
            if !raw.iter().any(|b| decode_line(b).map(|l| l.seq == seq).unwrap_or(false)) {
                continue;
            }
            let mut out = Vec::new();
            for b in &raw {
                if decode_line(b).map(|l| l.seq == seq).unwrap_or(false) {
                    out.extend(f(b));
                } else {
                    out.extend_from_slice(b);
                }
            }
            out.extend_from_slice(&bytes[complete..]);
            fs::write(&path, out).unwrap();
            return;
        }
        panic!("line {seq} not found");
    }

    #[test]
    fn wp0364_check_source_is_read_only() {
        let dir = source("read_only", 4_000);
        let before = listing(&dir);
        let summary = check_source(&dir, u64::MAX).unwrap();
        let mut visited = Vec::new();
        fold_source(&dir, &summary, &mut |l| visited.push(l.seq)).unwrap();
        assert_eq!(listing(&dir), before, "names, sizes and times unchanged");
        assert!(summary.segments > 3, "{} segments", summary.segments);
        assert!(summary.damage.is_none() && !summary.torn_tail);
        let lines = all_lines(&dir);
        assert_eq!(summary.last_good_seq, lines.len() as u64);
        assert_eq!(summary.lines, lines.len() as u64);
        assert_eq!(summary.bound_store_id.as_deref(), Some(STORE));
        assert_eq!(summary.lines_per_kind["note.text"], 60);
        assert_eq!(summary.lines_per_kind["void"], 7);
        assert_eq!(summary.voided.len(), 7);
        // pass 2 skips voids and voided lines
        assert_eq!(visited.len() as u64, summary.lines - 14);
        assert!(visited.iter().all(|s| !summary.voided.contains(s)));
        // the folded values equal fold over all lines
        let mut kept = Vec::new();
        fold_source(&dir, &summary, &mut |l| kept.push(l.clone())).unwrap();
        assert_eq!(fold(&kept), fold(&lines));
        // a read-only copy is readable
        let ro = copy(&dir, "read_only_copy");
        for entry in fs::read_dir(&ro).unwrap().flatten() {
            let mut perms = entry.metadata().unwrap().permissions();
            perms.set_readonly(true);
            fs::set_permissions(entry.path(), perms).unwrap();
        }
        let again = check_source(&ro, u64::MAX).unwrap();
        assert_eq!((again.last_good_seq, again.head_sha.clone()), (summary.last_good_seq, summary.head_sha.clone()));
        // too large is refused before reading
        assert!(matches!(check_source(&dir, 100), Err(JournalError::TooLarge { .. })));
        // not a folder
        assert!(matches!(check_source(&dir.join("absent"), u64::MAX), Err(JournalError::Unavailable { .. })));
    }

    #[test]
    fn wp0364_check_source_finds_each_damage() {
        let dir = source("damage", 1_000_000);
        let clean = check_source(&dir, u64::MAX).unwrap();
        let k = 40u64;
        let expect = |d: &Path, seq: u64, why: &str| {
            let s = check_source(d, u64::MAX).unwrap();
            let damage = s.damage.clone().unwrap_or_else(|| panic!("{why}: no damage found"));
            assert_eq!((damage.seq, s.last_good_seq), (seq, seq - 1), "{why}: {damage:?}");
            assert_eq!(damage.segment, "sbj_00000001.jsonl", "{why}");
            assert_eq!(damage.line_in_segment, seq, "{why}");
            assert!(s.voided.iter().all(|v| *v < seq), "{why}");
            let mut last = 0;
            fold_source(d, &s, &mut |l| last = l.seq).unwrap();
            assert!(last < seq, "{why}: pass 2 stops before the damage");
            s
        };
        // a changed value that keeps the line canonical (its rev): found through the next line's chain
        let changed = copy(&dir, "changed_byte");
        edit_line(&changed, k, |b| {
            let mut value: Value = serde_json::from_slice(&b[..b.len() - 1]).unwrap();
            value["rev"] = json!(value["rev"].as_u64().unwrap() + 1);
            let mut out = handshake_canonical_json::jcs_bytes(&value).unwrap();
            out.push(b'\n');
            assert!(decode_line(&out).is_ok(), "still a canonical line");
            out
        });
        let s = expect(&changed, k, "changed byte");
        assert!(s.damage.unwrap().reason.contains("chain hash"));
        // a changed byte that breaks the canonical form
        let broken = copy(&dir, "noncanonical");
        edit_line(&broken, k, |b| String::from_utf8(b.to_vec()).unwrap().replacen(":", ": ", 1).into_bytes());
        expect(&broken, k, "non-canonical bytes");
        // a duplicate key
        let dup = copy(&dir, "duplicate_key");
        edit_line(&dup, k, |b| String::from_utf8(b.to_vec()).unwrap().replacen(r#""v":1}"#, r#""v":1,"v":1}"#, 1).into_bytes());
        expect(&dup, k, "duplicate key");
        // a seq gap (line k left out)
        let gap = copy(&dir, "seq_gap");
        edit_line(&gap, k, |_| Vec::new());
        let s = expect(&gap, k, "seq gap");
        assert!(s.damage.unwrap().reason.contains("seq 41"));
        // a swapped line (k and k+1)
        let swapped = copy(&dir, "swapped");
        let lines: Vec<Vec<u8>> = {
            let bytes = fs::read(swapped.join("sbj_00000001.jsonl")).unwrap();
            complete_lines(&bytes).0.iter().map(|b| b.to_vec()).collect()
        };
        let mut out = Vec::new();
        for (i, b) in lines.iter().enumerate() {
            let i = i as u64 + 1;
            out.extend_from_slice(if i == k { &lines[k as usize] } else if i == k + 1 { &lines[k as usize - 1] } else { b });
        }
        fs::write(swapped.join("sbj_00000001.jsonl"), out).unwrap();
        expect(&swapped, k, "swapped line");
        // the original is untouched and clean
        let again = check_source(&dir, u64::MAX).unwrap();
        assert_eq!((again.last_good_seq, again.head_sha), (clean.last_good_seq, clean.head_sha));
    }

    #[test]
    fn wp0364_missing_segment_number_is_damage() {
        let dir = source("missing_segment", 3_000);
        let full = check_source(&dir, u64::MAX).unwrap();
        assert!(full.segments >= 4);
        let holed = test_dir("missing_segment_copy");
        for (number, path) in list_segments(&dir).unwrap() {
            if number != 3 {
                fs::copy(path, holed.join(segment_name(number))).unwrap();
            }
        }
        let s = check_source(&holed, u64::MAX).unwrap();
        let damage = s.damage.clone().unwrap();
        assert_eq!(damage.segment, "sbj_00000003.jsonl");
        assert!(damage.reason.contains("missing"));
        let first_of_three = all_lines(&dir.clone()).len() as u64 - all_lines_from(&dir, 3);
        assert_eq!(s.last_good_seq, first_of_three);
        assert_eq!(damage.seq, first_of_three + 1);
        // missing segment 1: the copy starts at 2
        let late = test_dir("missing_first_copy");
        for (number, path) in list_segments(&dir).unwrap() {
            if number != 1 {
                fs::copy(path, late.join(segment_name(number))).unwrap();
            }
        }
        let s = check_source(&late, u64::MAX).unwrap();
        assert_eq!((s.last_good_seq, s.damage.unwrap().segment), (0, "sbj_00000001.jsonl".to_string()));
        assert_eq!(s.head_sha, ZERO_PREV);
    }

    fn all_lines_from(dir: &Path, from_segment: u32) -> u64 {
        list_segments(dir)
            .unwrap()
            .into_iter()
            .filter(|(n, _)| *n >= from_segment)
            .map(|(_, p)| complete_lines(&fs::read(p).unwrap()).0.len() as u64)
            .sum()
    }

    #[test]
    fn wp0364_torn_tail_is_not_damage() {
        let dir = source("torn", 1_000_000);
        let clean = check_source(&dir, u64::MAX).unwrap();
        let torn = copy(&dir, "torn_copy");
        let path = torn.join("sbj_00000001.jsonl");
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(br#"{"actor":"oper"#);
        fs::write(&path, bytes).unwrap();
        let s = check_source(&torn, u64::MAX).unwrap();
        assert!(s.torn_tail && s.damage.is_none());
        assert_eq!((s.last_good_seq, s.head_sha.clone()), (clean.last_good_seq, clean.head_sha));
        // the journal leaves a fragment and goes on in the next segment: still not damage
        let cfg = JournalConfig::new(torn.clone(), test_dir("torn_mirror"));
        let journal = Journal::open(cfg).unwrap();
        journal.append(&[note("after", 1, "after the crash")]).unwrap();
        drop(journal);
        let s = check_source(&torn, u64::MAX).unwrap();
        assert!(s.torn_tail && s.damage.is_none());
        assert_eq!(s.last_good_seq, clean.last_good_seq + 1);
    }

    #[test]
    fn wp0364_status_file_ignored() {
        let dir = source("status", 1_000_000);
        let clean = check_source(&dir, u64::MAX).unwrap();
        let copy = copy(&dir, "status_copy");
        // a lagging, wrong or unreadable status file changes nothing
        fs::write(copy.join(crate::STATUS_FILE), b"{\"last_seq\":0,\"last_sha\":\"x\",\"last_checkpoint_seq\":0}").unwrap();
        let s = check_source(&copy, u64::MAX).unwrap();
        assert_eq!((s.last_good_seq, s.head_sha.clone(), s.bound_store_id.clone()), (clean.last_good_seq, clean.head_sha.clone(), clean.bound_store_id.clone()));
        fs::write(copy.join(crate::STATUS_FILE), b"not json").unwrap();
        fs::write(copy.join("notes.txt"), b"other files are not read").unwrap();
        fs::write(copy.join("sbj_1.jsonl"), b"not a segment name").unwrap();
        let s = check_source(&copy, u64::MAX).unwrap();
        assert_eq!((s.last_good_seq, s.segments), (clean.last_good_seq, clean.segments));
        // a WP-0359 journal (checkpoints without store id) has no bound store id
        let old = test_dir("status_old");
        let journal = Journal::open(JournalConfig::new(old.join("p"), old.join("m"))).unwrap();
        journal.append(&[note("a", 1, "x")]).unwrap();
        journal.checkpoint(Map::new(), 1).unwrap();
        drop(journal);
        let s = check_source(&old.join("p"), u64::MAX).unwrap();
        assert_eq!(s.bound_store_id, None);
        assert_eq!(s.lines_per_kind.get("checkpoint"), Some(&1));
        // an empty folder: nothing, no damage
        let empty = test_dir("status_empty");
        let s = check_source(&empty, u64::MAX).unwrap();
        assert_eq!((s.segments, s.last_good_seq, s.head_sha.as_str()), (0, 0, ZERO_PREV));
    }

    #[test]
    fn wp0364_reader_beside_live_writer() {
        let dir = test_dir("live");
        let journal = std::sync::Arc::new(Journal::open(JournalConfig::new(dir.join("p"), dir.join("m"))).unwrap());
        let writer = {
            let journal = journal.clone();
            std::thread::spawn(move || {
                for i in 0..300u64 {
                    journal.append(&[note(&format!("w{}", i % 11), i + 1, &format!("live {i}"))]).unwrap();
                }
            })
        };
        let mut checks = 0;
        let mut last = 0;
        while !writer.is_finished() || checks == 0 {
            let s = check_source(&dir.join("p"), u64::MAX).unwrap();
            assert!(s.damage.is_none(), "{:?}", s.damage);
            assert!(s.last_good_seq >= last);
            last = s.last_good_seq;
            let mut seen = 0;
            fold_source(&dir.join("p"), &s, &mut |_| seen += 1).unwrap();
            checks += 1;
            std::thread::sleep(Duration::from_millis(1));
        }
        writer.join().unwrap();
        // the writer was never blocked and the final state reads whole
        let s = check_source(&dir.join("p"), u64::MAX).unwrap();
        assert_eq!(s.last_good_seq, journal.last().unwrap().seq);
        assert_eq!(s.head_sha, journal.last().unwrap().sha256);
        assert!(checks > 0);
        assert_eq!(json!(s.damage), json!(null));
    }
}
