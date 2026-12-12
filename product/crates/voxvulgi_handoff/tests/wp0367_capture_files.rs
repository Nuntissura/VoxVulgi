//! WP-0367 (decisions capture-sequence, hard-link, staging, picture-types; A09, A29): the file steps
//! of a fetched picture with a counting file layer over real temp folders (new per test, under the
//! cargo target folder, left in place: tests delete nothing outside their own temp folders).

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use voxvulgi_handoff::capture::{
    self, final_state, is_part_name, list_parts, part_matches, part_path, picture_type, place_part, place_part_with, remove_part, store_path, with_retry_using,
    write_part, write_part_with, FinalState, Files, PartWrite, Place, StdFiles, STAGING_DIR,
};
use voxvulgi_handoff::LINK_UNSUPPORTED_CODES;

fn fresh(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0367_handoff_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn jpeg(n: u32) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0];
    b.extend((0..3_001u32).map(|i| (i.wrapping_mul(n + 7) % 251) as u8));
    b
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The real file system, recording every call (op, path) and failing links with `link_error`.
#[derive(Default)]
struct Counting {
    calls: Mutex<Vec<(&'static str, PathBuf)>>,
    link_error: Mutex<Option<i32>>,
    sleeps: Mutex<Vec<Duration>>,
}

impl Counting {
    fn calls(&self) -> Vec<(&'static str, PathBuf)> {
        self.calls.lock().unwrap().clone()
    }
    fn note(&self, op: &'static str, path: &Path) {
        self.calls.lock().unwrap().push((op, path.to_path_buf()));
    }
}

impl Files for Counting {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        self.note("create_dir_all", path);
        StdFiles.create_dir_all(path)
    }
    fn create_new(&self, path: &Path) -> io::Result<File> {
        self.note("create_new", path);
        StdFiles.create_new(path)
    }
    fn open(&self, path: &Path) -> io::Result<File> {
        self.note("open", path);
        StdFiles.open(path)
    }
    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.note("hard_link", to);
        match *self.link_error.lock().unwrap() {
            Some(code) => Err(io::Error::from_raw_os_error(code)),
            None => StdFiles.hard_link(from, to),
        }
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.note("remove_file", path);
        StdFiles.remove_file(path)
    }
    fn sleep(&self, duration: Duration) {
        self.sleeps.lock().unwrap().push(duration);
    }
}

#[test]
fn wp0367_capture_part_named_by_scrape_id_and_flushed() {
    let root = fresh("part");
    let bytes = jpeg(1);
    let id = sha(&bytes);
    let seen = Mutex::new(None);
    let part = part_path(&root, &id);
    assert_eq!(part, root.join(".staging").join(format!("cap-{id}.part")));
    assert_eq!(write_part(&root, &id, &bytes, &|| *seen.lock().unwrap() = Some(fs::metadata(&part).unwrap().len())).unwrap(), PartWrite::Written);
    assert_eq!(*seen.lock().unwrap(), Some((bytes.len() / 2) as u64), "half the bytes are on disk when half_written runs");
    assert_eq!(fs::read(&part).unwrap(), bytes);
    assert!(part_matches(&root, &id).unwrap());
    assert_eq!(list_parts(&root).unwrap(), vec![id.clone()]);
    // the same bytes again: nothing written
    let layer = Counting::default();
    assert_eq!(write_part_with(&layer, &root, &id, &bytes, &|| panic!("not written again")).unwrap(), PartWrite::AlreadyEqual);
    assert!(layer.calls().iter().all(|(op, _)| *op != "remove_file"), "an equal part is kept: {:?}", layer.calls());
    // names: only cap-<64 lowercase hex>.part
    assert_eq!(is_part_name(&format!("cap-{id}.part")), Some(id.clone()));
    for other in [format!("attach-{id}.part"), format!("cap-{}.part", id.to_uppercase()), format!("cap-{id}.jpg"), format!("{id}.part"), "cap-.part".into()] {
        assert_eq!(is_part_name(&other), None, "{other}");
    }
    assert_eq!(store_path(&root, &id, "jpg"), root.join(&id[..3]).join(format!("{id}.jpg")));
    assert_eq!(STAGING_DIR, ".staging");
    assert!(list_parts(&fresh("no_staging")).unwrap().is_empty(), "a missing .staging lists nothing");
    // the source flushes before close
    let source = include_str!("../src/capture.rs");
    let body = &source[source.find("pub fn write_part_with").unwrap()..source.find("/// Place the part").unwrap()];
    assert!(body.contains("sync_all()") && body.find("half_written()").unwrap() < body.find("sync_all()").unwrap());
}

#[test]
fn wp0367_capture_refuses_mismatched_bytes_before_any_file_call() {
    let root = fresh("mismatch");
    let layer = Counting::default();
    let bytes = jpeg(2);
    for id in [sha(&jpeg(3)), "abc".into(), sha(&bytes).to_uppercase()] {
        let err = write_part_with(&layer, &root, &id, &bytes, &|| panic!("nothing written")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
    assert!(layer.calls().is_empty(), "no file call: {:?}", layer.calls());
    assert!(!root.join(STAGING_DIR).exists());
}

#[test]
fn wp0367_torn_part_is_replaced_not_a_conflict() {
    let root = fresh("torn");
    let bytes = jpeg(4);
    let id = sha(&bytes);
    fs::create_dir_all(root.join(STAGING_DIR)).unwrap();
    fs::write(part_path(&root, &id), &bytes[..bytes.len() / 2]).unwrap();
    assert!(!part_matches(&root, &id).unwrap());
    let layer = Counting::default();
    assert_eq!(write_part_with(&layer, &root, &id, &bytes, &|| {}).unwrap(), PartWrite::Written);
    assert_eq!(fs::read(part_path(&root, &id)).unwrap(), bytes);
    let removed: Vec<PathBuf> = layer.calls().into_iter().filter(|(op, _)| *op == "remove_file").map(|(_, p)| p).collect();
    assert_eq!(removed, vec![part_path(&root, &id)], "only the torn part itself is removed");
    // placing it then works (no store conflict)
    assert_eq!(place_part(&root, &id, "jpg"), Place::Linked);
}

#[test]
fn wp0367_place_by_hard_link_never_overwrites() {
    let root = fresh("place");
    let bytes = jpeg(5);
    let id = sha(&bytes);
    assert_eq!(place_part(&root, &id, "jpg"), Place::NoPart);
    write_part(&root, &id, &bytes, &|| {}).unwrap();
    let layer = Counting::default();
    assert_eq!(place_part_with(&layer, &root, &id, "jpg"), Place::Linked);
    assert_eq!(layer.calls().iter().filter(|(op, _)| *op == "hard_link").count(), 1);
    assert!(layer.calls().iter().all(|(op, _)| *op != "remove_file" && *op != "create_new"), "{:?}", layer.calls());
    assert_eq!(fs::read(store_path(&root, &id, "jpg")).unwrap(), bytes);
    assert_eq!(final_state(&root, &id, "jpg").unwrap(), FinalState::Equal);
    assert!(part_path(&root, &id).exists(), "the part stays until the rows are written");
    // second time: the same bytes at the name
    assert_eq!(place_part(&root, &id, "jpg"), Place::AlreadyEqual);
    // a final name holding other bytes is a conflict and stays untouched
    let other = jpeg(6);
    let other_id = sha(&other);
    write_part(&root, &other_id, &other, &|| {}).unwrap();
    fs::create_dir_all(root.join(&other_id[..3])).unwrap();
    fs::write(store_path(&root, &other_id, "jpg"), b"damaged").unwrap();
    assert_eq!(final_state(&root, &other_id, "jpg").unwrap(), FinalState::Different);
    assert_eq!(place_part(&root, &other_id, "jpg"), Place::Conflict);
    assert_eq!(fs::read(store_path(&root, &other_id, "jpg")).unwrap(), b"damaged");
    assert_eq!(final_state(&root, &other_id, "png").unwrap(), FinalState::Absent);
    // remove_part removes only the part
    assert!(remove_part(&root, &id).unwrap());
    assert!(!remove_part(&root, &id).unwrap(), "absent: Ok(false)");
    assert!(store_path(&root, &id, "jpg").exists());
}

#[test]
fn wp0367_link_unsupported_codes_stop() {
    let root = fresh("codes");
    let bytes = jpeg(7);
    let id = sha(&bytes);
    write_part(&root, &id, &bytes, &|| {}).unwrap();
    for code in LINK_UNSUPPORTED_CODES {
        let layer = Counting::default();
        *layer.link_error.lock().unwrap() = Some(code);
        assert_eq!(place_part_with(&layer, &root, &id, "jpg"), Place::NotLinkable(code));
        assert_eq!(layer.calls().iter().filter(|(op, _)| *op == "hard_link").count(), 1, "code {code} is not retried");
        assert!(layer.sleeps.lock().unwrap().is_empty());
        assert!(!store_path(&root, &id, "jpg").exists(), "no copy fallback");
    }
    assert_eq!(LINK_UNSUPPORTED_CODES, [17, 1, 50, 1142]);
    // a sharing violation is retried, then answered with its code
    let layer = Counting::default();
    *layer.link_error.lock().unwrap() = Some(32);
    assert_eq!(place_part_with(&layer, &root, &id, "jpg"), Place::NotLinkable(32));
    assert!(layer.calls().iter().filter(|(op, _)| *op == "hard_link").count() > 5);
    assert_eq!(layer.sleeps.lock().unwrap().iter().sum::<Duration>(), Duration::from_millis(2_000));
}

/// An ISO-BMFF `ftyp` box with the major brand and the compatible brands.
fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
    let size = 16 + 4 * compatible.len();
    let mut b = (size as u32).to_be_bytes().to_vec();
    b.extend_from_slice(b"ftyp");
    b.extend_from_slice(major);
    b.extend_from_slice(&[0, 0, 0, 0]);
    for brand in compatible {
        b.extend_from_slice(*brand);
    }
    b.extend_from_slice(b"\0\0\0\x08meta");
    b
}

#[test]
fn wp0367_picture_type_from_bytes_only() {
    let mut bmp = b"BM".to_vec();
    bmp.extend_from_slice(&[0; 20]);
    let table: Vec<(Vec<u8>, Option<&str>)> = vec![
        (jpeg(1), Some("jpg")),
        (vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0], Some("png")),
        (b"GIF89a......".to_vec(), Some("gif")),
        (b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(), Some("webp")),
        (bmp, Some("bmp")),
        (b"II*\0\x08\0\0\0".to_vec(), Some("tif")),
        (ftyp(b"avif", &[b"mif1", b"miaf"]), Some("avif")),
        (ftyp(b"avis", &[b"msf1"]), Some("avif")),
        (ftyp(b"mif1", &[b"avif"]), Some("avif")),
        (ftyp(b"heic", &[b"mif1", b"heic"]), Some("heic")),
        (ftyp(b"heix", &[]), Some("heic")),
        (ftyp(b"mif1", &[b"mif1", b"heic"]), Some("heic")),
        (ftyp(b"msf1", &[b"hevc", b"heis"]), Some("heic")),
        (ftyp(b"mif1", &[b"mif1", b"miaf"]), None),
        (ftyp(b"isom", &[b"mp41"]), None),
        (b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script/></svg>".to_vec(), None),
        (b"plain text that says heic".to_vec(), None),
        (b"\0\0\0\x18ftypheic".to_vec(), None),
        (Vec::new(), None),
    ];
    for (bytes, want) in table {
        assert_eq!(picture_type(&bytes), want, "{:?}", &bytes[..bytes.len().min(24)]);
    }
}

#[test]
fn wp0367_heif_compatible_brand_is_heic() {
    // recheck N9: a HEIF whose major brand is mif1 or msf1 with heic among its compatible brands
    assert_eq!(picture_type(&ftyp(b"mif1", &[b"heic"])), Some("heic"));
    assert_eq!(picture_type(&ftyp(b"msf1", &[b"msf1", b"heic"])), Some("heic"));
    assert_eq!(picture_type(&ftyp(b"mif1", &[b"heim"])), Some("heic"));
    // a compatible brand past the box's declared end does not count
    let mut cut = ftyp(b"mif1", &[b"mif1"]);
    cut.splice(20..20, *b"heic");
    assert_eq!(picture_type(&cut), None);
}

#[test]
fn wp0367_fs_retry_only_on_5_32_33() {
    for code in [5, 32, 33] {
        let sleeps = Mutex::new(Vec::new());
        let calls = AtomicUsize::new(0);
        let answer: io::Result<u8> = with_retry_using(&|d| sleeps.lock().unwrap().push(d), || {
            if calls.fetch_add(1, Ordering::SeqCst) < 3 { Err(io::Error::from_raw_os_error(code)) } else { Ok(7) }
        });
        assert_eq!(answer.unwrap(), 7);
        assert_eq!(*sleeps.lock().unwrap(), [1, 2, 4].map(Duration::from_millis).to_vec(), "code {code}");
        // always failing: waits 1, 2, 4 ... 256, then 256s, at most 2,000 ms in total
        let sleeps = Mutex::new(Vec::new());
        let err = with_retry_using(&|d| sleeps.lock().unwrap().push(d), || -> io::Result<()> { Err(io::Error::from_raw_os_error(code)) }).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(code));
        let waits = sleeps.into_inner().unwrap();
        assert_eq!(&waits[..9], &[1, 2, 4, 8, 16, 32, 64, 128, 256].map(Duration::from_millis));
        assert!(waits.iter().all(|d| *d <= Duration::from_millis(256)));
        assert_eq!(waits.iter().sum::<Duration>(), Duration::from_millis(2_000));
    }
    for code in [2, 3, 17, 80, 183, 1142] {
        let calls = AtomicUsize::new(0);
        let err = with_retry_using(&|_| panic!("no wait for code {code}"), || -> io::Result<()> {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::from_raw_os_error(code))
        })
        .unwrap_err();
        assert_eq!((err.raw_os_error(), calls.load(Ordering::SeqCst)), (Some(code), 1));
    }
    assert_eq!(capture::RETRY_CODES, [5, 32, 33]);
}

#[test]
fn wp0367_capture_rs_never_renames_and_removes_only_the_part() {
    let source = include_str!("../src/capture.rs");
    assert!(!source.contains("rename("), "capture.rs never renames");
    assert!(!source.contains("remove_dir"), "capture.rs removes no folder");
    // fs::remove_file only in the real layer; every layered removal is of part_path
    assert_eq!(source.matches("fs::remove_file(").count(), 1);
    assert_eq!(source.matches("files.remove_file(").count(), 1);
    let remove = &source[source.find("pub fn remove_part_with").unwrap()..source.find("/// The scrape ids of the").unwrap()];
    assert!(remove.contains("let part = part_path(data_root, scrape_id);") && remove.contains("files.remove_file(&part)"));
    // the only write under <3 hex> is the hard link; no copy
    assert_eq!(source.matches("files.hard_link(").count(), 1);
    assert!(!source.contains("fs::copy") && !source.contains("io::copy"));
}

#[test]
fn wp0367_place_rs_untouched() {
    // recheck N3: place.rs is not edited; its public codes stay re-exported (lib.rs) and pinned by
    // tests/wp0365_place.rs; the git diff check is in the MT-04 log.
    let place = include_str!("../src/place.rs");
    assert!(place.contains("pub const LINK_UNSUPPORTED_CODES: [i32; 4] = [17, 1, 50, 1142];"));
    assert!(include_str!("../src/lib.rs").contains("pub use place::{create_folder, recover_part, How, Placed, Placer, LINK_UNSUPPORTED_CODES};"));
    let capture = include_str!("../src/capture.rs");
    assert!(!capture.contains("Placer") && !capture.contains("[17, 1, 50, 1142]"), "no second copy of Placer's logic or of the codes");
}
