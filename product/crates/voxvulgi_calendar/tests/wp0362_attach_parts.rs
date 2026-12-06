//! WP-0362 D16 (A26; decision mt06-defects): where the time of a picture part goes, and a 10 MB
//! PNG through parts stored within the budget. The breakdown times, per part, the base64 decode,
//! `put_part` (open, length check, append) and one `sync_data` of the staged file, each alone; the
//! end-to-end run sends the parts as the bridge does (base64 text) and adds the picture. Numbers go
//! to `WP0362_PARTS_OUT` when set (wp_runs/WP-0362/rem_mt06/mt02/).

use std::time::Instant;

use sha2::{Digest, Sha256};
use voxvulgi_calendar::attach::{decode_base64, encode_base64, finish_upload, put_part, put_part_base64};

const TEN_MB: usize = 10_000_000;

fn png(len: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut x: u32 = 0x9E37_79B9;
    bytes.extend((0..len - 8).map(|_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    }));
    bytes
}

fn data_root(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("wp0362_calendar").join(format!("{name}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn upload_id(n: u32) -> String {
    format!("66666666-6666-4666-8666-{n:012x}")
}

/// Per-part costs at the old part size (65,536 bytes), each step alone (milliseconds, means).
#[test]
fn wp0362_part_cost_breakdown() {
    let root = data_root("parts_breakdown");
    let bytes = png(TEN_MB);
    let parts: Vec<String> = bytes.chunks(65_536).map(encode_base64).collect();
    let id = upload_id(1);
    let (mut decode_us, mut put_us, mut sync_us) = (0u128, 0u128, 0u128);
    let staged = root.join(".staging").join(format!("attach-{id}.part"));
    for (i, text) in parts.iter().enumerate() {
        let t = Instant::now();
        let raw = decode_base64(text).unwrap();
        decode_us += t.elapsed().as_micros();
        let t = Instant::now();
        put_part(&root, &id, i as u32, parts.len() as u32, &raw).unwrap();
        put_us += t.elapsed().as_micros();
        let t = Instant::now();
        std::fs::OpenOptions::new().append(true).open(&staged).unwrap().sync_data().unwrap();
        sync_us += t.elapsed().as_micros();
    }
    let n = parts.len() as u128;
    let result = serde_json::json!({"parts": parts.len(), "part_bytes": 65_536, "decode_ms_per_part": decode_us as f64 / n as f64 / 1000.0,
        "put_part_ms_per_part": put_us as f64 / n as f64 / 1000.0, "sync_data_ms_per_part": sync_us as f64 / n as f64 / 1000.0});
    println!("WP0362 PART BREAKDOWN {result}");
    if let Some(out) = std::env::var_os("WP0362_PARTS_OUT") {
        std::fs::write(std::path::PathBuf::from(out).with_extension("breakdown.json"), serde_json::to_string_pretty(&result).unwrap()).unwrap();
    }
}

/// A 10 MB PNG in parts of the largest size the bridge carries, as base64 text, then the add: the
/// crate's share within 3 s with room left for the bridge, the bytes stored equal, no staging left.
#[test]
fn wp0362_ten_mb_png_through_parts_within_budget() {
    let root = data_root("parts_budget");
    let bytes = png(TEN_MB);
    let sha = hex::encode(Sha256::digest(&bytes));
    for part_bytes in [voxvulgi_calendar::PART_BYTES, voxvulgi_calendar::MAX_UPLOAD_PART_BYTES] {
        let id = upload_id(2 + part_bytes as u32);
        let texts: Vec<String> = bytes.chunks(part_bytes).map(encode_base64).collect();
        let started = Instant::now();
        for (i, text) in texts.iter().enumerate() {
            put_part_base64(&root, &id, i as u32, texts.len() as u32, text).unwrap();
        }
        let parts_ms = started.elapsed().as_millis() as u64;
        let stored = finish_upload(&root, &id, &sha, bytes.len() as u64).unwrap();
        let total_ms = started.elapsed().as_millis() as u64;
        let path = voxvulgi_calendar::attach::attachment_path(&root, &stored.scrape_id, &stored.file_type);
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "stored bytes equal");
        assert!(!root.join(".staging").join(format!("attach-{id}.part")).exists(), "staging name removed");
        let result = serde_json::json!({"parts": texts.len(), "part_bytes": part_bytes, "parts_ms": parts_ms, "total_ms": total_ms,
            "ms_per_part": parts_ms as f64 / texts.len() as f64, "reused_file": stored.reused_file});
        println!("WP0362 PARTS {result}");
        if let Some(out) = std::env::var_os("WP0362_PARTS_OUT") {
            std::fs::write(std::path::PathBuf::from(out).with_extension(format!("{part_bytes}.json")), serde_json::to_string_pretty(&result).unwrap()).unwrap();
        }
        assert!(total_ms < 1_500, "crate share {total_ms} ms for {} parts of {part_bytes}", texts.len());
    }
}
