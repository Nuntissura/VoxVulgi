//! In-memory index of the tile files (size and last access), built by scanning the two-level
//! layout on the maintenance thread, and the least-recently-used eviction plan (VV-0357-TD-013
//! to TD-015).

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    disk::{is_reparse, plain_folder, PART_SUFFIX},
    key::folder_of,
    TileKey,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub size: u64,
    pub last_access_ms: u64,
}

#[derive(Default)]
pub(crate) struct Index {
    entries: HashMap<String, Entry>,
    used_bytes: u64,
    pub ready: bool,
    /// Changes with the cache root; a scan of an older root is discarded.
    pub generation: u64,
}

impl Index {
    pub fn used_bytes(&self) -> u64 {
        self.used_bytes
    }

    pub fn len(&self) -> u64 {
        self.entries.len() as u64
    }

    /// Records a hit or a write: the file's size and now as its last access.
    pub fn touch(&mut self, name: &str, size: u64, now_ms: u64) {
        let entry = Entry { size, last_access_ms: now_ms };
        if let Some(previous) = self.entries.insert(name.to_owned(), entry) {
            self.used_bytes -= previous.size;
        }
        self.used_bytes += size;
    }

    pub fn remove(&mut self, name: &str) {
        if let Some(previous) = self.entries.remove(name) {
            self.used_bytes -= previous.size;
        }
    }

    /// Adds scanned files; entries touched while the scan ran keep their newer values.
    pub fn merge_scan(&mut self, scanned: Vec<(String, Entry)>) {
        for (name, entry) in scanned {
            if !self.entries.contains_key(&name) {
                self.used_bytes += entry.size;
                self.entries.insert(name, entry);
            }
        }
        self.ready = true;
    }

    pub fn reset(&mut self) {
        self.entries.clear();
        self.used_bytes = 0;
        self.ready = false;
        self.generation += 1;
    }

    /// Least recently used first, until the remaining bytes are at most `evict_to`.
    pub fn eviction_plan(&self, evict_to: u64) -> Vec<String> {
        if self.used_bytes <= evict_to {
            return Vec::new();
        }
        let mut oldest: Vec<(&String, &Entry)> = self.entries.iter().collect();
        oldest.sort_by(|a, b| a.1.last_access_ms.cmp(&b.1.last_access_ms).then_with(|| a.0.cmp(b.0)));
        let mut remaining = self.used_bytes;
        let mut plan = Vec::new();
        for (name, entry) in oldest {
            if remaining <= evict_to {
                break;
            }
            remaining -= entry.size;
            plan.push(name.clone());
        }
        plan
    }
}

pub(crate) struct ScanResult {
    pub entries: Vec<(String, Entry)>,
    pub removed_parts: u64,
}

/// Lists tile files in `<root>/<2 hex>/`, skipping reparse points and anything that is not a
/// tile name in its own fan-out folder; removes `.part` files older than `part_max_age`.
pub(crate) fn scan(root: &Path, part_max_age: Duration, stop: &AtomicBool) -> ScanResult {
    let mut result = ScanResult { entries: Vec::new(), removed_parts: 0 };
    let Ok(top) = fs::read_dir(root) else { return result };
    let now = SystemTime::now();
    for sub in top.flatten() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let sub_name = sub.file_name().to_string_lossy().into_owned();
        if !is_fan_out_name(&sub_name) {
            continue;
        }
        let Some(folder) = plain_folder(root, &sub_name) else { continue };
        let Ok(files) = fs::read_dir(&folder) else { continue };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let Ok(metadata) = fs::symlink_metadata(file.path()) else { continue };
            if !metadata.is_file() || is_reparse(&metadata) {
                continue;
            }
            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
            if let Some(tile) = name.strip_suffix(PART_SUFFIX) {
                let old = now.duration_since(modified).is_ok_and(|age| age > part_max_age);
                if old && TileKey::from_file_name(tile).is_some() && fs::remove_file(file.path()).is_ok() {
                    result.removed_parts += 1;
                }
                continue;
            }
            if TileKey::from_file_name(&name).is_some_and(|key| folder_of(&key.item_id) == sub_name) {
                let last_access_ms = modified.duration_since(UNIX_EPOCH).map_or(0, |age| age.as_millis() as u64);
                result.entries.push((name, Entry { size: metadata.len(), last_access_ms }));
            }
        }
    }
    result
}

fn is_fan_out_name(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_merge_and_plan_least_recently_used() {
        let mut index = Index::default();
        index.touch("new", 10, 500);
        index.merge_scan(vec![
            ("a".into(), Entry { size: 40, last_access_ms: 100 }),
            ("b".into(), Entry { size: 30, last_access_ms: 300 }),
            ("c".into(), Entry { size: 20, last_access_ms: 200 }),
            ("new".into(), Entry { size: 99, last_access_ms: 1 }),
        ]);
        assert!(index.ready);
        assert_eq!(index.used_bytes(), 100);
        assert_eq!(index.eviction_plan(100), Vec::<String>::new());
        assert_eq!(index.eviction_plan(50), vec!["a".to_string(), "c".to_string()]);
        index.touch("a", 40, 900);
        assert_eq!(index.eviction_plan(70), vec!["c".to_string(), "b".to_string()]);
        assert_eq!(index.eviction_plan(80), vec!["c".to_string()]);
        index.remove("c");
        assert_eq!(index.used_bytes(), 80);
        index.reset();
        assert_eq!((index.used_bytes(), index.len(), index.ready, index.generation), (0, 0, false, 1));
    }
}
