//! A small J1-shaped old job for the WP-0365 host store tests (VV-0365-TD-043 layout): the three
//! folders one level deep, both lists, the roster, decoys (cookie files, media_events, a deeper
//! folder, a quarantine folder, .gitkeep, a 0-byte file, a text file named .jpg), one picture in
//! kept and rejects, one hash named by two rows, one row whose sha256 differs, two rows naming
//! missing files, one file no list names, an unreadable list line and claim rows for every
//! claimed-day rule. Built under the test's own folder (same volume as the profile); never deleted.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const TASK: &str = "task_wp0365_hostjob_01";

pub struct Job {
    pub task_dir: PathBuf,
    /// Picture file name -> SHA-256, per lane folder.
    pub kept: BTreeMap<String, String>,
    pub rejects: BTreeMap<String, String>,
    pub small: BTreeMap<String, String>,
    pub unlisted: String,
}

impl Job {
    /// Distinct hashes the lists name and the folders hold (what a bring-in without
    /// include_unlisted registers), and the rejects among them.
    pub fn expected(&self) -> (std::collections::BTreeSet<String>, std::collections::BTreeSet<String>) {
        let unlisted = &self.kept[&self.unlisted];
        let all = self.kept.values().chain(self.rejects.values()).chain(self.small.values()).filter(|h| *h != unlisted).cloned().collect();
        (all, self.rejects.values().cloned().collect())
    }
}

pub fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// Distinct bytes that sniff as JPEG (the isolated import needs no decoder).
pub fn jpeg(n: usize) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00];
    bytes.extend(format!("wp0365 host fixture picture {n:05}").as_bytes());
    bytes.extend([0xFF, 0xD9]);
    bytes
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> String {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), bytes).unwrap();
    sha(bytes)
}

fn lines(rows: &[Value]) -> String {
    rows.iter().map(|r| format!("{r}\n")).collect()
}

/// Builds the job under `root` (a new folder) and answers its names and hashes.
pub fn build(root: &Path, start: usize) -> Job {
    let task_dir = root.join(TASK);
    let kept_dir = task_dir.join("intake").join("accepted");
    let rejects_dir = kept_dir.join("operator_rejects");
    let small_dir = task_dir.join("intake").join("supplemental_sub1080_unique_images");
    let (mut kept, mut rejects, mut small) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for i in 0..10 {
        let name = format!("{TASK}.b0001.i{i:07}.jpg");
        kept.insert(name.clone(), put(&kept_dir, &name, &jpeg(start + i)));
    }
    let both = jpeg(start + 50);
    kept.insert("both_lanes.jpg".into(), put(&kept_dir, "both_lanes.jpg", &both));
    rejects.insert("both_lanes.jpg".into(), put(&rejects_dir, "both_lanes.jpg", &both));
    for i in 0..3 {
        let name = format!("{TASK}.r0001.i{i:07}.jpg");
        rejects.insert(name.clone(), put(&rejects_dir, &name, &jpeg(start + 20 + i)));
        let name = format!("{TASK}.s0001.i{i:07}.webp.jpg");
        small.insert(name.clone(), put(&small_dir, &name, &jpeg(start + 30 + i)));
    }
    let unlisted = "no_list_names_me.jpg".to_owned();
    kept.insert(unlisted.clone(), put(&kept_dir, &unlisted, &jpeg(start + 60)));
    // Not pictures, decoys and folders never opened.
    for dir in [&kept_dir, &rejects_dir, &small_dir] {
        put(dir, ".gitkeep", b"");
    }
    put(&kept_dir, "empty.jpg", b"");
    put(&kept_dir, "notes_named.jpg", b"this is text, not a picture");
    put(&kept_dir.join("deeper"), "deep.jpg", &jpeg(start + 70));
    put(&small_dir.join("quarantine_dupes"), "q.jpg", &jpeg(start + 71));
    let notes = task_dir.join("assistant_workspace").join("notes");
    for dir in [&task_dir, &notes] {
        put(dir, "cookie.json", b"{\"never\": \"opened\"}");
        put(dir, "x_cookies.txt", b"never opened");
    }
    let logs = task_dir.join("logs");
    put(&logs, &format!("{TASK}.media_events.jsonl"), b"{\"never\":\"opened\"}\n");
    // media_items: one row per kept and reject picture, the claim rules on kept 0..8.
    let kept_names: Vec<String> = kept.keys().filter(|n| n.contains(".b0001.")).cloned().collect();
    let sources = [
        json!({"event_date": "2026-04-04", "source_page_title": "2004-02-29", "source_account": "x:@summer"}),
        json!({"source_family": "a:b", "direct_url": "https://example.invalid/p/1.jpg"}),
        json!({"event_date_token": "260301", "event_label": "250426"}),
        json!({"event_label": "music core 251224 stage"}),
        json!({"event_id": "evt_250101_fanmeeting"}),
        json!({"seed_id": "01_seed_kpopping_260404_music_core_daily_fanmeeting"}),
        json!({"seed_id": "seed_261340_bad_day"}),
        json!({"source_url": "https://example.invalid/status/11111111-1111-4111-8111-111111111111"}),
        json!({}),
        json!({}),
    ];
    let mut media: Vec<Value> = kept_names.iter().zip(sources.iter()).enumerate().map(|(i, (name, source))| json!({
        "item_id": format!("m{i:04}"), "canonical_filename": name, "current_lane": "accepted", "current_path": format!("intake/accepted/{name}"),
        "original_filename": if i == 7 { "x_240229_a.jpg".to_owned() } else { format!("orig_{i}.jpg") }, "sha256": kept[name],
        "width": 1080, "height": 1350, "short_side": 1080, "review_status": "accepted", "gate_result": "pass",
        "accepted_at": "2026-05-24T16:30:21Z", "source": source, "correction": "agent prose, not kept", "headshot_review": {"x": 1},
    })).collect();
    // One hash named by two rows; one row whose sha256 differs from its file.
    media.push(json!({"item_id": "m0100", "canonical_filename": kept_names[0], "current_lane": "accepted", "sha256": kept[&kept_names[0]], "source": {"event_date": "2025-09-23"}}));
    media[2]["sha256"] = json!("0".repeat(64));
    media.push(json!({"item_id": "m0200", "canonical_filename": "both_lanes.jpg", "current_lane": "accepted", "sha256": kept["both_lanes.jpg"], "source": {}}));
    for name in rejects.keys().filter(|n| n.contains(".r0001.")) {
        media.push(json!({"item_id": format!("r-{name}"), "current_path": format!("intake/accepted/operator_rejects/{name}"), "current_lane": "operator_rejects", "sha256": rejects[name], "source": {"seed_id": "seed_250505_x"}}));
    }
    for missing in ["missing_one.jpg", "missing_two.jpg"] {
        media.push(json!({"item_id": missing, "canonical_filename": missing, "current_lane": "accepted", "sha256": sha(missing.as_bytes()), "source": {}}));
    }
    let mut text = lines(&media);
    text.push_str("this line is not JSON\n");
    put(&logs, &format!("{TASK}.media_items.jsonl"), text.as_bytes());
    let sub: Vec<Value> = small.iter().enumerate().map(|(i, (name, hash))| json!({
        "sub1080_item_id": format!("s{i}"), "canonical_filename": name, "sha256": hash, "accepted_at": "2026-05-24T16:30:21Z",
        "quality_checks": {"not": "kept"}, "source": {"event_date": "2025-09-23", "event_date_token": "250923", "event_label": "Inkigayo", "target_subject": "x:@summer"},
    })).collect();
    put(&logs, &format!("{TASK}.supplemental_sub1080_unique_images.jsonl"), lines(&sub).as_bytes());
    let roster = json!({"accounts": [
        {"handle": "Summer_Fan_01", "uid": "1001", "type": "fansite"},
        {"handle": "@summerdaily", "uid": "1002", "type": "fansite"},
        {"handle": "a:b", "uid": "1003", "type": "fan"},
    ]});
    put(&notes, "x_fansite_registry.json", roster.to_string().as_bytes());
    Job { task_dir, kept, rejects, small, unlisted }
}

/// `(relative name, size, modified, created)` of every entry one level deep in the job root, the
/// three folders and logs/ (the zero-write listing, without last access). Each entry's metadata is
/// read through its own path (the file record), not from the parent's directory index, which NTFS
/// updates lazily for folders.
pub fn listing(job: &Job) -> Vec<(String, u64, Option<std::time::SystemTime>, Option<std::time::SystemTime>, bool)> {
    let dirs = ["", "intake/accepted", "intake/accepted/operator_rejects", "intake/supplemental_sub1080_unique_images", "logs", "assistant_workspace/notes"];
    let mut out = Vec::new();
    for rel in dirs {
        let dir = rel.split('/').filter(|p| !p.is_empty()).fold(job.task_dir.clone(), |p, part| p.join(part));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = std::fs::metadata(entry.path()).unwrap();
            out.push((format!("{rel}/{}", entry.file_name().to_string_lossy()), meta.len(), meta.modified().ok(), meta.created().ok(), meta.is_dir()));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}
