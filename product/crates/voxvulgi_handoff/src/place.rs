//! Placing one picture into a Facial folder (decision facial-placement, VV-0364-TD-024).
//!
//! 1. The candidate name is the item's stored scrape id, or the SHA-256 of the source read now.
//!    When `<candidate>.<type>` is already in the folder the picture is not placed again.
//! 2. Hard-link the source to `<candidate>.part` with the linker (production: `std::fs::hard_link`,
//!    which fails when the name exists). When the link fails with raw OS error 17
//!    (ERROR_NOT_SAME_DEVICE), 1 (ERROR_INVALID_FUNCTION, exFAT and FAT), 50 (ERROR_NOT_SUPPORTED)
//!    or 1142 (ERROR_TOO_MANY_LINKS), copy into a `.part` opened with `create_new` instead.
//! 3. Hash the `.part` bytes; the final name `<hash>.<type>` comes from those bytes, so a name
//!    always equals the placed bytes even when the library file changed after it was hashed.
//! 4. Place the final name with the linker from the `.part` (fails when the name exists; a
//!    `rename` is never used because it replaces an existing file on Windows). On a volume without
//!    hard links (the same four codes) the `.part` bytes are copied into the final name opened
//!    with `create_new`, which also never replaces a file.
//! 5. Remove the `.part` this call created (the only file this crate ever removes).
//!
//! An existing final name is `AlreadyThere` when its size equals the source size (hashed too when
//! `verify` is true), else `Conflict`; it is left untouched either way.
//!
//! WP-0365 (VV-0365-TD-012): [`Placer::link_only`] never copies (a link that is not possible here
//! answers `Unreadable` "not linkable (OS error N)"), and [`recover_part`] finishes a `.part` a
//! crash left in the Sourcebook store.

use crate::hash::{is_scrape_id, sha256_file, BUFFER_BYTES};
use crate::list::PlacementList;
use crate::sniff::{sniff_type, SNIFF_BYTES};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Raw OS errors of a hard link that mean "not possible here", answered by a copy.
pub const LINK_UNSUPPORTED_CODES: [i32; 4] = [17, 1, 50, 1142];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Link,
    Copy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Placed {
    /// Placed now as `<scrape_id>.<file_type>`.
    Placed { scrape_id: String, file_type: String, bytes: u64, how: How },
    /// The folder already holds this picture.
    AlreadyThere { scrape_id: String },
    /// A different file holds the name; left untouched.
    Conflict { name: String },
    /// The placement list names this picture but it is gone from the folder (Facial or the
    /// operator removed it); it is not put back.
    RemovedSince { scrape_id: String },
    /// The source could not be read or placed; nothing is left behind.
    Unreadable { reason: String },
}

type Linker = Box<dyn Fn(&Path, &Path) -> io::Result<()> + Send + Sync>;

pub struct Placer {
    linker: Linker,
    /// WP-0365: never copy; a link that is not possible here is `Unreadable`.
    link_only: bool,
}

impl Default for Placer {
    fn default() -> Self {
        Placer::new()
    }
}

/// `<root>/<folder id>/`, created when absent (the folder id must be a scrape id).
pub fn create_folder(root: &Path, folder_id: &str) -> io::Result<PathBuf> {
    if !is_scrape_id(folder_id) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a Facial folder is named by a 64-character scrape id"));
    }
    let folder = root.join(folder_id);
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn link_unsupported(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| LINK_UNSUPPORTED_CODES.contains(&code))
}

fn not_linkable(error: &io::Error) -> Placed {
    Placed::Unreadable { reason: format!("not linkable (OS error {})", error.raw_os_error().unwrap_or(0)) }
}

/// Stream `from` into a new file `to` (create_new: fails when `to` exists), then sync it.
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut buffer = vec![0u8; BUFFER_BYTES];
    let result = (|| -> io::Result<()> {
        loop {
            let n = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            out.write_all(&buffer[..n])?;
        }
        out.sync_all()
    })();
    if result.is_err() {
        drop(out);
        // the file this call created, never another
        let _ = fs::remove_file(to);
    }
    result
}

fn head(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; SNIFF_BYTES];
    let mut filled = 0;
    while filled < SNIFF_BYTES {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_owned)
}

impl Placer {
    /// The production placer: `std::fs::hard_link`.
    pub fn new() -> Placer {
        Placer { linker: Box::new(|from, to| fs::hard_link(from, to)), link_only: false }
    }

    /// A placer with another linker (tests fail it by raw OS error code).
    pub fn with_linker(linker: impl Fn(&Path, &Path) -> io::Result<()> + Send + Sync + 'static) -> Placer {
        Placer { linker: Box::new(linker), link_only: false }
    }

    /// WP-0365: the production placer that never copies: a link failing with raw OS error 17, 1,
    /// 50 or 1142 answers `Unreadable { reason: "not linkable (OS error N)" }`.
    pub fn link_only() -> Placer {
        Placer { link_only: true, ..Placer::new() }
    }

    /// WP-0365: [`Placer::link_only`] with another linker (tests).
    pub fn link_only_with_linker(linker: impl Fn(&Path, &Path) -> io::Result<()> + Send + Sync + 'static) -> Placer {
        Placer { link_only: true, ..Placer::with_linker(linker) }
    }

    /// An existing final name: the same picture when the size equals (and, with `verify`, the
    /// bytes hash to the name), else a conflict.
    fn existing(&self, path: &Path, scrape_id: &str, size: u64, verify: bool) -> Placed {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let same_size = fs::metadata(path).map(|m| m.is_file() && m.len() == size).unwrap_or(false);
        let same = same_size && (!verify || sha256_file(path, &|| false).map(|(h, _)| h == scrape_id).unwrap_or(false));
        if same {
            Placed::AlreadyThere { scrape_id: scrape_id.to_owned() }
        } else {
            Placed::Conflict { name }
        }
    }

    /// Place `source` into `folder` (decision facial-placement). `expected` is the item's stored
    /// scrape id, if any; the answer's scrape id is always the hash of the placed bytes (compare it
    /// with `expected` to see whether the stored hash changed).
    pub fn place(&self, source: &Path, folder: &Path, expected: Option<&str>, verify: bool) -> Placed {
        let unreadable = |what: &str, e: io::Error| Placed::Unreadable { reason: format!("{what}: {e}") };
        let source_size = match fs::metadata(source) {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => return Placed::Unreadable { reason: "the source is not a file".into() },
            Err(e) => return unreadable("the source cannot be read", e),
        };
        let ext = extension(source);
        let source_type = match head(source) {
            Ok(h) => sniff_type(&h, ext.as_deref()),
            Err(e) => return unreadable("the source cannot be read", e),
        };
        let candidate = match expected.filter(|e| is_scrape_id(e)) {
            Some(id) => id.to_owned(),
            None => match sha256_file(source, &|| false) {
                Ok((hash, _)) => hash,
                Err(e) => return unreadable("the source cannot be hashed", e),
            },
        };
        let first_final = folder.join(format!("{candidate}.{source_type}"));
        if fs::symlink_metadata(&first_final).is_ok() {
            return self.existing(&first_final, &candidate, source_size, verify);
        }
        let part = folder.join(format!("{candidate}.part"));
        if fs::symlink_metadata(&part).is_ok() {
            // Not this call's file: left as it is and reported.
            return Placed::Conflict { name: format!("{candidate}.part") };
        }
        let how = match (self.linker)(source, &part) {
            Ok(()) => How::Link,
            Err(e) if link_unsupported(&e) && self.link_only => return not_linkable(&e),
            Err(e) if link_unsupported(&e) => match copy_new(source, &part) {
                Ok(()) => How::Copy,
                Err(e) => return unreadable("the picture could not be copied", e),
            },
            Err(e) => return unreadable("the picture could not be linked", e),
        };
        // From here on the `.part` is this call's own file and is removed before returning.
        let outcome = self.finish(&part, folder, ext.as_deref(), how, verify);
        let _ = fs::remove_file(&part);
        outcome
    }

    fn finish(&self, part: &Path, folder: &Path, ext: Option<&str>, how: How, verify: bool) -> Placed {
        let (scrape_id, bytes) = match sha256_file(part, &|| false) {
            Ok(v) => v,
            Err(e) => return Placed::Unreadable { reason: format!("the placed bytes cannot be read: {e}") },
        };
        let file_type = match head(part) {
            Ok(h) => sniff_type(&h, ext),
            Err(e) => return Placed::Unreadable { reason: format!("the placed bytes cannot be read: {e}") },
        };
        let final_path = folder.join(format!("{scrape_id}.{file_type}"));
        let placed = match (self.linker)(part, &final_path) {
            Ok(()) => Ok(()),
            Err(e) if link_unsupported(&e) && self.link_only => return not_linkable(&e),
            Err(e) if link_unsupported(&e) => copy_new(part, &final_path),
            Err(e) => Err(e),
        };
        match placed {
            Ok(()) => Placed::Placed { scrape_id, file_type, bytes, how },
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.existing(&final_path, &scrape_id, bytes, verify),
            Err(e) => Placed::Unreadable { reason: format!("the picture could not be placed: {e}") },
        }
    }

    /// [`Placer::place`], except that a picture the folder's placement list names and the folder
    /// no longer holds is `RemovedSince` and not put back (decision facial-placement). The
    /// candidate is `expected`, or the source's hash when there is none.
    pub fn place_listed(&self, source: &Path, folder: &Path, expected: Option<&str>, verify: bool, list: Option<&PlacementList>) -> Placed {
        if let Some(list) = list {
            let candidate = match expected.filter(|e| is_scrape_id(e)) {
                Some(id) => id.to_owned(),
                None => match sha256_file(source, &|| false) {
                    Ok((hash, _)) => hash,
                    Err(e) => return Placed::Unreadable { reason: format!("the source cannot be hashed: {e}") },
                },
            };
            if list.missing_from(folder).contains(&candidate) {
                return Placed::RemovedSince { scrape_id: candidate };
            }
            return self.place(source, folder, Some(&candidate), verify);
        }
        self.place(source, folder, expected, verify)
    }
}

/// WP-0365 (VV-0365-TD-012): finish a `<scrape_id>.part` a crash left in `folder`. `AlreadyThere`
/// when `<scrape_id>.<file_type>` already holds bytes hashing to the scrape id (a leftover `.part`
/// with those bytes is then removed); `Placed` when the `.part` hashes to the scrape id and gave the
/// final name by a hard link (copied with `create_new` where links are not possible), the `.part`
/// then removed; `Conflict` when the final name or the `.part` holds other bytes (left untouched);
/// `Unreadable { reason: "no part" }` when there is no `.part`.
pub fn recover_part(folder: &Path, scrape_id: &str, file_type: &str) -> Placed {
    let final_path = folder.join(format!("{scrape_id}.{file_type}"));
    let part = folder.join(format!("{scrape_id}.part"));
    let hashes_to_id = |path: &Path| sha256_file(path, &|| false).ok().filter(|(h, _)| h == scrape_id).map(|(_, bytes)| bytes);
    let part_there = fs::symlink_metadata(&part).is_ok();
    if fs::symlink_metadata(&final_path).is_ok() {
        if hashes_to_id(&final_path).is_none() {
            return Placed::Conflict { name: format!("{scrape_id}.{file_type}") };
        }
        if part_there && hashes_to_id(&part).is_some() {
            // the `.part` of this store's own placement, holding the same bytes as the final name
            let _ = fs::remove_file(&part);
        }
        return Placed::AlreadyThere { scrape_id: scrape_id.to_owned() };
    }
    if !part_there {
        return Placed::Unreadable { reason: "no part".into() };
    }
    let Some(bytes) = hashes_to_id(&part) else {
        return Placed::Conflict { name: format!("{scrape_id}.part") };
    };
    let placed = match fs::hard_link(&part, &final_path) {
        Ok(()) => Ok(()),
        Err(e) if link_unsupported(&e) => copy_new(&part, &final_path),
        Err(e) => Err(e),
    };
    match placed {
        Ok(()) => {
            let _ = fs::remove_file(&part);
            Placed::Placed { scrape_id: scrape_id.to_owned(), file_type: file_type.to_owned(), bytes, how: How::Link }
        }
        Err(e) => Placed::Unreadable { reason: format!("the picture could not be placed: {e}") },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_dir;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn jpeg(n: u8, len: usize) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
        bytes.extend((0..len).map(|i| (i as u8).wrapping_mul(n).wrapping_add(n)));
        bytes
    }

    fn library(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let lib = dir.join("library");
        fs::create_dir_all(&lib).unwrap();
        let path = lib.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut out: Vec<String> = fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        out.sort();
        out
    }

    fn hash_of(bytes: &[u8]) -> String {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(bytes))
    }

    #[test]
    fn wp0364_place_link_then_copy_on_each_error_code() {
        let dir = test_dir("link_copy");
        let bytes = jpeg(3, 5_000);
        let source = library(&dir, "IMG 0001 Name Event.JPG", &bytes);
        let id = hash_of(&bytes);
        // same volume: a hard link, named by the scrape id, the .part removed
        let folder = create_folder(&dir.join("handoff"), &"1".repeat(64)).unwrap();
        let placed = Placer::new().place(&source, &folder, None, false);
        assert_eq!(placed, Placed::Placed { scrape_id: id.clone(), file_type: "jpg".into(), bytes: bytes.len() as u64, how: How::Link });
        assert_eq!(names(&folder), vec![format!("{id}.jpg")]);
        assert_eq!(fs::read(folder.join(format!("{id}.jpg"))).unwrap(), bytes);
        // each "not possible here" code: a copy (both steps fail the same way on such a volume)
        for code in LINK_UNSUPPORTED_CODES {
            let folder = create_folder(&dir.join(format!("handoff_{code}")), &"2".repeat(64)).unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let placer = Placer::with_linker(move |_, _| {
                seen.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::from_raw_os_error(code))
            });
            let placed = placer.place(&source, &folder, Some(&id), false);
            assert_eq!(placed, Placed::Placed { scrape_id: id.clone(), file_type: "jpg".into(), bytes: bytes.len() as u64, how: How::Copy }, "code {code}");
            assert_eq!(calls.load(Ordering::SeqCst), 2, "code {code}: link tried for the .part and the final name");
            assert_eq!(names(&folder), vec![format!("{id}.jpg")], "code {code}");
            assert_eq!(fs::read(folder.join(format!("{id}.jpg"))).unwrap(), bytes);
        }
        // only the first step fails (another volume): copy into .part, final name by a real link
        let folder = create_folder(&dir.join("handoff_cross"), &"3".repeat(64)).unwrap();
        let first = Arc::new(AtomicUsize::new(0));
        let n = first.clone();
        let placer = Placer::with_linker(move |from, to| {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(io::Error::from_raw_os_error(17))
            } else {
                fs::hard_link(from, to)
            }
        });
        assert!(matches!(placer.place(&source, &folder, None, false), Placed::Placed { how: How::Copy, .. }));
        assert_eq!(names(&folder), vec![format!("{id}.jpg")]);
        // any other error: unreadable, nothing left behind, nothing copied
        let folder = create_folder(&dir.join("handoff_denied"), &"4".repeat(64)).unwrap();
        let placer = Placer::with_linker(|_, _| Err(io::Error::from_raw_os_error(5)));
        assert!(matches!(placer.place(&source, &folder, None, false), Placed::Unreadable { .. }));
        assert!(names(&folder).is_empty());
        // a missing source
        assert!(matches!(Placer::new().place(&dir.join("absent.jpg"), &folder, None, false), Placed::Unreadable { .. }));
        assert!(names(&folder).is_empty());
        assert!(create_folder(&dir, "not-a-scrape-id").is_err());
    }

    #[test]
    fn wp0364_place_never_overwrites() {
        let dir = test_dir("never_overwrite");
        let bytes = jpeg(5, 4_000);
        let source = library(&dir, "a.jpg", &bytes);
        let id = hash_of(&bytes);
        let folder = create_folder(&dir.join("handoff"), &"5".repeat(64)).unwrap();
        // a different file under the picture's final name: conflict, left byte-identical
        let squatter = folder.join(format!("{id}.jpg"));
        fs::write(&squatter, b"someone else's bytes").unwrap();
        assert_eq!(Placer::new().place(&source, &folder, Some(&id), false), Placed::Conflict { name: format!("{id}.jpg") });
        assert_eq!(Placer::new().place(&source, &folder, None, false), Placed::Conflict { name: format!("{id}.jpg") });
        assert_eq!(fs::read(&squatter).unwrap(), b"someone else's bytes");
        assert_eq!(names(&folder), vec![format!("{id}.jpg")], "no .part left");
        // same size but other bytes: already there without verify, a conflict with verify
        let folder = create_folder(&dir.join("handoff2"), &"6".repeat(64)).unwrap();
        let same_size = folder.join(format!("{id}.jpg"));
        fs::write(&same_size, vec![0u8; bytes.len()]).unwrap();
        assert_eq!(Placer::new().place(&source, &folder, Some(&id), false), Placed::AlreadyThere { scrape_id: id.clone() });
        assert_eq!(Placer::new().place(&source, &folder, Some(&id), true), Placed::Conflict { name: format!("{id}.jpg") });
        assert_eq!(fs::read(&same_size).unwrap(), vec![0u8; bytes.len()]);
        // placed once, then again: already there, no new file
        let folder = create_folder(&dir.join("handoff3"), &"7".repeat(64)).unwrap();
        assert!(matches!(Placer::new().place(&source, &folder, None, false), Placed::Placed { .. }));
        assert_eq!(Placer::new().place(&source, &folder, Some(&id), true), Placed::AlreadyThere { scrape_id: id.clone() });
        assert_eq!(Placer::new().place(&source, &folder, None, false), Placed::AlreadyThere { scrape_id: id.clone() });
        // two library files with equal bytes: one file in the folder
        let twin = library(&dir, "twin.jpeg", &bytes);
        assert_eq!(Placer::new().place(&twin, &folder, None, false), Placed::AlreadyThere { scrape_id: id.clone() });
        assert_eq!(names(&folder).len(), 1);
        // a .part that is not this call's own: reported, left as it is
        let folder = create_folder(&dir.join("handoff4"), &"8".repeat(64)).unwrap();
        fs::write(folder.join(format!("{id}.part")), b"left by a crash").unwrap();
        assert_eq!(Placer::new().place(&source, &folder, None, false), Placed::Conflict { name: format!("{id}.part") });
        assert_eq!(fs::read(folder.join(format!("{id}.part"))).unwrap(), b"left by a crash");
        // the source is never changed
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }

    #[test]
    fn wp0364_place_name_from_placed_bytes() {
        let dir = test_dir("name_from_bytes");
        let old = jpeg(7, 3_000);
        let new = jpeg(9, 3_100);
        let source = library(&dir, "changing.png", &new);
        let folder = create_folder(&dir.join("handoff"), &"9".repeat(64)).unwrap();
        // the stored scrape id is stale (the file changed after it was hashed): the name comes from
        // the placed bytes, and the answer says so
        let stale = hash_of(&old);
        let placed = Placer::new().place(&source, &folder, Some(&stale), false);
        let fresh = hash_of(&new);
        assert_eq!(placed, Placed::Placed { scrape_id: fresh.clone(), file_type: "jpg".into(), bytes: new.len() as u64, how: How::Link });
        assert_eq!(names(&folder), vec![format!("{fresh}.jpg")], "type from bytes, not the .png extension; no stale name");
        for name in names(&folder) {
            let (id, _) = name.split_once('.').unwrap();
            assert_eq!(id, hash_of(&fs::read(folder.join(&name)).unwrap()));
        }
        // unknown bytes keep a short extension
        let raw = library(&dir, "clip.HEIC", b"\0\0\0\x18ftypheic....");
        assert!(matches!(Placer::new().place(&raw, &folder, None, false), Placed::Placed { ref file_type, .. } if file_type == "heic"));
    }
}
