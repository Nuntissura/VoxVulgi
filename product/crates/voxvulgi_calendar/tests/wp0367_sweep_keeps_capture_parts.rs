//! WP-0367 (decision staging; A14): WP-0362's staging sweep removes only its own
//! `attach-<lowercase uuid>.part` names, so a capture part `cap-<scrape id>.part` (pending or not)
//! survives it however old it is. The folder is new under the cargo target folder.

use std::path::Path;

use sha2::{Digest, Sha256};
use voxvulgi_calendar::attach::sweep_staging;
use voxvulgi_handoff::capture::{part_path, write_part, STAGING_DIR};

#[test]
fn wp0367_sweep_keeps_capture_parts() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0367_sweep_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let bytes = b"\xFF\xD8\xFF\xE0 a fetched picture".to_vec();
    let scrape_id = hex::encode(Sha256::digest(&bytes));
    write_part(&root, &scrape_id, &bytes, &|| {}).unwrap();
    let attach = root.join(STAGING_DIR).join("attach-66666666-6666-4666-8666-000000000001.part");
    std::fs::write(&attach, b"an upload part").unwrap();
    // two hours after both were last written
    let written = std::fs::metadata(part_path(&root, &scrape_id)).unwrap().modified().unwrap();
    let now_ms = written.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 + 2 * 3_600_000;
    assert_eq!(sweep_staging(&root, now_ms), 1, "the sweep ran and removed its own old upload part");
    assert!(!attach.exists());
    assert_eq!(std::fs::read(part_path(&root, &scrape_id)).unwrap(), bytes, "the capture part survives");
    assert_eq!(sweep_staging(&root, now_ms + 7 * 24 * 3_600_000), 0);
    assert!(part_path(&root, &scrape_id).exists());
}
