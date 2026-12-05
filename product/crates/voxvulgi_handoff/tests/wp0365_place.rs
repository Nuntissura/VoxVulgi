//! WP-0365 (VV-0365-TD-012): `Placer::link_only` answers each "not possible here" link code as
//! not linkable and never copies; `recover_part` finishes a crash's `.part` in four outcomes.
//! Every folder is new under the cargo target folder and left in place (tests delete nothing).

use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use voxvulgi_handoff::{recover_part, How, Placed, Placer, LINK_UNSUPPORTED_CODES};

fn fresh(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0365_handoff_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn jpeg(n: u8, len: usize) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend((0..len).map(|i| (i as u8).wrapping_mul(n).wrapping_add(n)));
    bytes
}

fn hash_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn names(folder: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    out.sort();
    out
}

#[test]
fn wp0365_link_only_refuses_each_code_and_never_copies() {
    let dir = fresh("link_only");
    let bytes = jpeg(3, 4_000);
    let source = dir.join("job_picture.jpg");
    fs::write(&source, &bytes).unwrap();
    let id = hash_of(&bytes);
    for code in LINK_UNSUPPORTED_CODES {
        let folder = dir.join(format!("store_{code}"));
        fs::create_dir_all(&folder).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let placer = Placer::link_only_with_linker(move |_, _| {
            seen.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::from_raw_os_error(code))
        });
        assert_eq!(placer.place(&source, &folder, Some(&id), false), Placed::Unreadable { reason: format!("not linkable (OS error {code})") }, "code {code}");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "code {code}: one link tried, no copy");
        assert!(names(&folder).is_empty(), "code {code}: nothing left behind");
    }
    // the final link failing (the .part linked): not linkable, the .part removed
    let folder = dir.join("store_final");
    fs::create_dir_all(&folder).unwrap();
    let n = Arc::new(AtomicUsize::new(0));
    let first = n.clone();
    let placer = Placer::link_only_with_linker(move |from, to| if first.fetch_add(1, Ordering::SeqCst) == 0 { fs::hard_link(from, to) } else { Err(io::Error::from_raw_os_error(1142)) });
    assert_eq!(placer.place(&source, &folder, Some(&id), false), Placed::Unreadable { reason: "not linkable (OS error 1142)".into() });
    assert!(names(&folder).is_empty());
    // another error stays what it was
    let placer = Placer::link_only_with_linker(|_, _| Err(io::Error::from_raw_os_error(5)));
    assert!(matches!(placer.place(&source, &folder, Some(&id), false), Placed::Unreadable { reason } if reason.starts_with("the picture could not be linked")));
    // the production link-only placer links on one volume, named by the scrape id
    let folder = dir.join("store_real");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(Placer::link_only().place(&source, &folder, Some(&id), false), Placed::Placed { scrape_id: id.clone(), file_type: "jpg".into(), bytes: bytes.len() as u64, how: How::Link });
    assert_eq!(names(&folder), vec![format!("{id}.jpg")]);
    // the copying placer is unchanged: it copies on the same codes
    let folder = dir.join("store_copy");
    fs::create_dir_all(&folder).unwrap();
    let placer = Placer::with_linker(|_, _| Err(io::Error::from_raw_os_error(17)));
    assert!(matches!(placer.place(&source, &folder, Some(&id), false), Placed::Placed { how: How::Copy, .. }));
    assert_eq!(fs::read(&source).unwrap(), bytes, "the source is never changed");
}

#[test]
fn wp0365_recover_part_four_outcomes() {
    let dir = fresh("recover");
    let bytes = jpeg(5, 3_000);
    let id = hash_of(&bytes);
    let source = dir.join("job_picture.jpg");
    fs::write(&source, &bytes).unwrap();

    // none: no part
    let folder = dir.join("none");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::Unreadable { reason: "no part".into() });
    assert!(names(&folder).is_empty());

    // a crash after the .part link: the final name by a link, the .part removed
    let folder = dir.join("part");
    fs::create_dir_all(&folder).unwrap();
    fs::hard_link(&source, folder.join(format!("{id}.part"))).unwrap();
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::Placed { scrape_id: id.clone(), file_type: "jpg".into(), bytes: bytes.len() as u64, how: How::Link });
    assert_eq!(names(&folder), vec![format!("{id}.jpg")]);
    assert_eq!(fs::read(folder.join(format!("{id}.jpg"))).unwrap(), bytes);

    // a crash after the final link: already there (and a leftover .part with the bytes removed)
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::AlreadyThere { scrape_id: id.clone() });
    fs::hard_link(&source, folder.join(format!("{id}.part"))).unwrap();
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::AlreadyThere { scrape_id: id.clone() });
    assert_eq!(names(&folder), vec![format!("{id}.jpg")]);

    // other bytes under the .part: a conflict, left untouched
    let folder = dir.join("conflict");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("{id}.part")), b"someone else's bytes").unwrap();
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::Conflict { name: format!("{id}.part") });
    assert_eq!(fs::read(folder.join(format!("{id}.part"))).unwrap(), b"someone else's bytes");
    // other bytes under the final name: a conflict, both left untouched
    fs::write(folder.join(format!("{id}.jpg")), b"not the picture").unwrap();
    assert_eq!(recover_part(&folder, &id, "jpg"), Placed::Conflict { name: format!("{id}.jpg") });
    assert_eq!(names(&folder), vec![format!("{id}.jpg"), format!("{id}.part")]);
    assert_eq!(fs::read(&source).unwrap(), bytes, "the source is never changed");
}
