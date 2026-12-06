//! WP-0362 (VV-0362-TD-040, TD-056; A26): picture parts staged in order, refusals storing nothing,
//! the store at `<data root>/attachments/<3 hex>/<scrape id>.<type>`, and the sweep removing only its
//! own old staging names (the paths through the commands are tested in voxvulgi_calendar_io).

use sha2::{Digest, Sha256};
use voxvulgi_calendar::attach::{finish_upload, put_part, sweep_staging};
use voxvulgi_calendar::PART_BYTES;

fn png(len: usize, seed: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend((0..len.saturating_sub(8)).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)));
    bytes
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

struct Root(std::path::PathBuf);

impl Root {
    /// A fresh data folder in the cargo target folder (left in place).
    fn new() -> Root {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("wp0362_calendar").join(format!("attach_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Root(dir)
    }
    fn data_root(&self) -> std::path::PathBuf {
        self.0.clone()
    }
}

#[test]
fn wp0362_staging_refusals_and_sweep() {
    let host = Root::new();
    let root = host.data_root();
    let staged = |id: &str| root.join(".staging").join(format!("attach-{id}.part"));
    let id = |n: u32| format!("33333333-3333-4333-8333-{n:012}");
    let bytes = png(PART_BYTES + 100, 3);
    // parts in order only; a refused part removes its upload's staging name at once (D16)
    assert!(put_part(&root, &id(1), 1, 2, &bytes[PART_BYTES..]).is_err(), "part 0 missing");
    put_part(&root, &id(1), 0, 2, &bytes[..PART_BYTES]).unwrap();
    assert!(staged(&id(1)).exists());
    assert!(put_part(&root, &id(1), 0, 2, &bytes[..PART_BYTES]).is_err(), "part 0 twice");
    assert!(!staged(&id(1)).exists(), "part 0 twice: staging removed");
    put_part(&root, &id(2), 0, 2, &bytes[..PART_BYTES]).unwrap();
    assert!(put_part(&root, &id(2), 2, 2, &bytes[..10]).is_err(), "index past total");
    assert!(!staged(&id(2)).exists(), "index past total: staging removed");
    put_part(&root, &id(3), 0, 3, &bytes[..PART_BYTES]).unwrap();
    assert!(put_part(&root, &id(3), 1, 3, &bytes[..100]).is_err(), "a middle part of another size");
    assert!(!staged(&id(3)).exists());
    assert!(put_part(&root, "NOT-A-UUID", 0, 1, &bytes[..10]).is_err());
    assert!(put_part(&root, "44444444-4444-4444-8444-444444444444", 0, 161, &bytes[..10]).is_err(), "at most 160 parts");
    assert!(put_part(&root, &id(4), 0, 2, &bytes[..1_000]).is_err(), "a first part under 65,536 bytes of several");
    assert!(put_part(&root, &id(4), 0, 2, &vec![0u8; voxvulgi_calendar::MAX_UPLOAD_PART_BYTES + 1]).is_err(), "a part over 96,000 bytes");
    // over 10 MiB in total: refused at the part that passes it, staging removed
    let big = vec![7u8; voxvulgi_calendar::MAX_UPLOAD_PART_BYTES];
    for i in 0..109 {
        put_part(&root, &id(5), i, 150, &big).unwrap();
    }
    assert!(put_part(&root, &id(5), 109, 150, &big).unwrap_err().message.contains("10 MiB"), "over-size");
    assert!(!staged(&id(5)).exists(), "over-size: staging removed");
    // a missing part, a hash mismatch, a wrong type, too large: refused, nothing stored, staging removed
    put_part(&root, &id(6), 0, 2, &bytes[..PART_BYTES]).unwrap();
    assert!(finish_upload(&root, &id(6), &sha(&bytes), bytes.len() as u64).is_err(), "the last part is missing");
    assert!(!staged(&id(6)).exists(), "missing part: staging removed");
    for (n, sha256, size, words) in [(7, "0".repeat(64), bytes.len() as u64, "SHA-256"), (8, sha(&bytes), 11 * 1024 * 1024, "10 MiB")] {
        put_part(&root, &id(n), 0, 2, &bytes[..PART_BYTES]).unwrap();
        put_part(&root, &id(n), 1, 2, &bytes[PART_BYTES..]).unwrap();
        assert!(finish_upload(&root, &id(n), &sha256, size).unwrap_err().message.contains(words), "{words}");
        assert!(!staged(&id(n)).exists(), "{words}: staging removed");
    }
    put_part(&root, &id(9), 0, 1, b"plain text, not a picture").unwrap();
    assert!(finish_upload(&root, &id(9), &sha(b"plain text, not a picture"), 25).unwrap_err().message.contains("PNG, JPEG, WebP or GIF"));
    assert!(!staged(&id(9)).exists(), "wrong type: staging removed");
    assert!(!root.join("attachments").exists(), "refusals store nothing");
    put_part(&root, &id(10), 0, 2, &bytes[..PART_BYTES]).unwrap();
    put_part(&root, &id(10), 1, 2, &bytes[PART_BYTES..]).unwrap();
    let stored = finish_upload(&root, &id(10), &sha(&bytes), bytes.len() as u64).unwrap();
    assert_eq!((stored.file_type.as_str(), stored.size), ("png", bytes.len() as u64));
    assert!(!staged(&id(10)).exists());
    // the sweep removes only its own attach-*.part names older than an hour (an upload left unfinished)
    put_part(&root, &id(11), 0, 2, &bytes[..PART_BYTES]).unwrap();
    let staging = root.join(".staging");
    std::fs::write(staging.join("other.part"), b"x").unwrap();
    std::fs::write(staging.join("attach-not-a-uuid.part"), b"x").unwrap();
    let now = voxvulgi_kernel::now_ms();
    assert_eq!(sweep_staging(&root, now), 0, "the unfinished upload is younger than an hour");
    assert_eq!(sweep_staging(&root, now + 3_600_000 + 60_000), 1, "the unfinished upload");
    assert!(!staged(&id(11)).exists());
    assert!(staging.join("other.part").exists() && staging.join("attach-not-a-uuid.part").exists());
}
