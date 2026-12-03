//! Picture hashing (lead decision picture-hashing, VV-0364-TD-020): available pictures without an
//! `sb_item.hash` are hashed one file at a time, streamed with a 1 MiB buffer and no lock of any
//! kind held while reading (VV-DBRUNTIME-003); then `item.hash` lines in chunks of at most 200
//! through the save sequence. Bounded per run by files, bytes and time; files over 512 MiB are
//! skipped; on an isolated profile only files inside the profile are read.

use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use voxvulgi_annotations::{plan_hashes_set, ItemIdentity, ItemRow, MAX_ITEMS_PER_CHUNK};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError};

use crate::ladder::read_identities;
use crate::{fresh_context, inside, Env, Progress};

pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const DAILY_MAX_FILES: usize = 2_000;
pub const DAILY_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DAILY_MAX_MS: u64 = 600_000;
const PAGE: usize = 200;
const COMMAND: &str = "sourcebook.pictures.hash";

/// UPSERT of the operational upkeep record (not journaled).
pub(crate) const UPKEEP_MERGE_SQL: &str = "UPSERT type::record('sb_meta', 'upkeep') MERGE $fields RETURN NONE;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashLimits {
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_ms: u64,
    pub max_file_bytes: u64,
}

impl HashLimits {
    /// The daily run's start values: 2,000 files, 2 GiB or 10 minutes, files up to 512 MiB.
    pub fn daily() -> HashLimits {
        HashLimits { max_files: DAILY_MAX_FILES, max_bytes: DAILY_MAX_BYTES, max_ms: DAILY_MAX_MS, max_file_bytes: MAX_FILE_BYTES }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HashReport {
    pub hashed: u64,
    pub bytes: u64,
    pub skipped_large: u64,
    pub unreadable: u64,
    pub outside_profile: u64,
    /// Bytes read per second of reading, in MB (10^6 bytes).
    pub mb_per_s: f64,
    /// Hashes the save sequence did not take (other changes kept reaching the items).
    pub busy: u64,
}

/// Writes `item.hash` for `(item id, hash)` pairs in chunks of at most 200; answers how many the
/// save sequence took. Items whose library row went away are left out.
pub fn write_hashes(env: &Env, command: &'static str, pairs: &[(String, String)], cancel: &CancelFlag) -> Result<(u64, u64), SbError> {
    let (mut written, mut busy) = (0u64, 0u64);
    for chunk in pairs.chunks(MAX_ITEMS_PER_CHUNK) {
        let ids: Vec<String> = chunk.iter().map(|(id, _)| id.clone()).collect();
        let mut planned = 0u64;
        let result = {
            let mut plan = || {
                let found = read_identities(env.port, &ids)?;
                let items: Vec<(ItemIdentity, Option<ItemRow>, String)> = chunk.iter()
                    .filter_map(|(id, hash)| found.get(id).map(|(identity, row)| (identity.clone(), row.clone(), hash.clone())))
                    .collect();
                planned = items.len() as u64;
                if items.is_empty() {
                    return Ok(voxvulgi_annotations::PlanOutcome::NothingToDo(json!({})));
                }
                plan_hashes_set(&items, &fresh_context(command, (env.now_ms)()))
            };
            env.saver.save(command, chunk.len(), cancel, &mut plan)
        };
        match result {
            Ok(_) => written += planned,
            Err(error) if error.code == ErrorCode::StoreConflict => busy += chunk.len() as u64,
            Err(error) if error.code == ErrorCode::Cancelled => break,
            Err(error) => return Err(error),
        }
    }
    Ok((written, busy))
}

/// Hashes pictures lacking a hash within `limits`. Cancel is checked between files and inside
/// a file's read.
pub fn run_picture_hashing(env: &Env, limits: HashLimits, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<HashReport, SbError> {
    let started = Instant::now();
    let mut report = HashReport::default();
    let mut reading = Duration::ZERO;
    let mut after: Option<String> = None;
    let mut files = 0usize;
    let over = |files: usize, bytes: u64| files >= limits.max_files || bytes >= limits.max_bytes || started.elapsed().as_millis() as u64 >= limits.max_ms;
    'pages: loop {
        if cancel.is_cancelled() || over(files, report.bytes) {
            break;
        }
        let page = env.pictures.pictures_without_hash(after.as_deref(), PAGE)?;
        let Some((last, _)) = page.last() else { break };
        after = Some(last.clone());
        let mut pairs = Vec::new();
        let mut stop = false;
        for (item_id, path) in &page {
            if cancel.is_cancelled() || over(files, report.bytes) {
                stop = true;
                break;
            }
            if env.isolated_root.as_deref().is_some_and(|root| !inside(root, path)) {
                report.outside_profile += 1;
                continue;
            }
            match std::fs::metadata(path) {
                Ok(meta) if meta.len() > limits.max_file_bytes => {
                    report.skipped_large += 1;
                    continue;
                }
                Ok(_) => {}
                Err(_) => {
                    report.unreadable += 1;
                    continue;
                }
            }
            files += 1;
            let read_started = Instant::now();
            let check = || cancel.is_cancelled();
            let result = voxvulgi_handoff::sha256_file(std::path::Path::new(path), &check);
            reading += read_started.elapsed();
            match result {
                Ok((hash, bytes)) => {
                    report.bytes += bytes;
                    pairs.push((item_id.clone(), hash));
                }
                Err(_) if cancel.is_cancelled() => {
                    stop = true;
                    break;
                }
                Err(_) => report.unreadable += 1,
            }
            progress(Progress { phase: "hash", done: report.hashed + pairs.len() as u64, total: limits.max_files.min(u64::MAX as usize) as u64 });
        }
        let (written, busy) = write_hashes(env, COMMAND, &pairs, &CancelFlag::new())?;
        report.hashed += written;
        report.busy += busy;
        if stop || page.len() < PAGE {
            break 'pages;
        }
    }
    let seconds = reading.as_secs_f64();
    report.mb_per_s = if seconds > 0.0 { (report.bytes as f64 / 1_000_000.0) / seconds } else { 0.0 };
    report.mb_per_s = (report.mb_per_s * 100.0).round() / 100.0;
    let _ = env.port.commit(UPKEEP_MERGE_SQL, json!({"fields": {"hash_last_run_ms": (env.now_ms)()}}));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_dir, Fake};
    use voxvulgi_kernel::lock_order::{self, LockLevel};
    use voxvulgi_kernel::SaveGate;

    #[test]
    fn wp0364_hashing_limits_and_no_lock_while_reading() {
        let dir = test_dir("hashing");
        let fake = Fake::default();
        let mut expected = Vec::new();
        for i in 0..5 {
            let path = dir.join(format!("p{i}.jpg"));
            let bytes = format!("picture {i}").repeat(10 * (i + 1));
            std::fs::write(&path, &bytes).unwrap();
            fake.library_item(&format!("pic-{i}"), "available", i as i64, &path.to_string_lossy());
            expected.push(format!("pic-{i}"));
        }
        // One file larger than the per-file limit, one unreadable path.
        // Both sort before the pictures (pages go by item id).
        let large = dir.join("large.jpg");
        std::fs::write(&large, vec![7u8; 4096]).unwrap();
        fake.library_item("a-large", "available", 9, &large.to_string_lossy());
        fake.library_item("a-gone", "available", 10, &dir.join("missing.jpg").to_string_lossy());
        // The save gate is free while files are read: another thread takes it at once meanwhile.
        let gate: &'static SaveGate = Box::leak(Box::new(SaveGate::new_for_test()));
        fake.set_gate(gate);
        let env = fake.env(None);
        let limits = HashLimits { max_files: 3, max_bytes: u64::MAX, max_ms: u64::MAX, max_file_bytes: 2048 };
        let reads_without_lock = std::sync::atomic::AtomicUsize::new(0);
        let progress = |_: Progress| {
            assert!(lock_order::held().is_empty(), "no lock is held while hashing");
            assert!(!lock_order::held().contains(&LockLevel::SaveLock));
            reads_without_lock.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(gate.enter(&CancelFlag::new(), Duration::from_millis(10)).is_ok(), "the gate is free between reads");
        };
        let report = run_picture_hashing(&env, limits, &progress, &CancelFlag::new()).unwrap();
        assert_eq!(report.hashed, 3, "{report:?}");
        assert_eq!((report.skipped_large, report.unreadable), (1, 1), "{report:?}");
        assert!(reads_without_lock.load(std::sync::atomic::Ordering::SeqCst) >= 3);
        assert!(report.mb_per_s >= 0.0 && report.bytes > 0);
        // item.hash lines through the save sequence, one per hashed picture, in one chunk.
        let saves = fake.saves();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].kinds, vec!["item.hash"; 3]);
        assert_eq!(fake.lock_violations_during_save(), 0);
        // The next run continues with the rest (limits per run).
        let again = run_picture_hashing(&env, HashLimits { max_file_bytes: 2048, ..HashLimits::daily() }, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(again.hashed, 2);
        assert_eq!(HashLimits::daily(), HashLimits { max_files: 2_000, max_bytes: 2 << 30, max_ms: 600_000, max_file_bytes: 512 << 20 });
        // An isolated profile reads only files inside it.
        let fake = Fake::default();
        fake.library_item("pic-out", "available", 1, &dir.join("p0.jpg").to_string_lossy());
        let other = test_dir("hashing_other_profile");
        let env = fake.env(Some(other));
        let report = run_picture_hashing(&env, HashLimits::daily(), &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!((report.hashed, report.outside_profile), (0, 1));
    }
}
