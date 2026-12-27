//! VV-SB-TD-002/003. The caller owns the database reservation and verifies capture ownership.
use crate::{capture::picture_type, is_scrape_id, sha256_file};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

fn conflict() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Ambiguous, unsafe or damaged Sourcebook picture home")
}

fn opaque(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Reject links, junctions and wrong file kinds before reading Sourcebook data.
pub fn plain(path: &Path, directory: bool) -> io::Result<bool> {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        value => value?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(conflict());
        }
    }
    if directory && !m.is_dir() || !directory && !m.is_file() {
        return Err(conflict());
    }
    Ok(true)
}

fn ensure_directory(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !plain(root, true)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let dir = root.join(id);
    if let Err(e) = fs::create_dir(&dir) {
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    if !plain(&dir, true)? {
        return Err(conflict());
    }
    Ok(dir)
}

/// Open-folder targets are bucket IDs, never paths provided by a client.
pub fn folder(root: &Path, bucket: &str) -> io::Result<PathBuf> {
    if !opaque(bucket) {
        return Err(conflict());
    }
    ensure_directory(root, bucket)
}

/// Serialize placement and moves of the same hash. A bounded array avoids a lock per image.
pub fn locked_path(root: &Path, hash: &str, ext: &str) -> io::Result<(MutexGuard<'static, ()>, PathBuf)> {
    static LOCKS: [Mutex<()>; 256] = [const { Mutex::new(()) }; 256];
    if !is_scrape_id(hash) || !(2..=5).contains(&ext.len()) || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        || matches!(ext, "part" | "json")
    {
        return Err(conflict());
    }
    let index = usize::from_str_radix(&hash[..2], 16).map_err(|_| conflict())?;
    let guard = LOCKS[index].lock().map_err(|_| conflict())?;
    let path = locate(root, hash, ext)?;
    Ok((guard, path))
}

/// Resolve the current home, defaulting to the legacy shard only for a new file.
pub fn resolve(root: &Path, hash: &str, ext: &str) -> io::Result<PathBuf> {
    Ok(locked_path(root, hash, ext)?.1)
}

fn locate(root: &Path, hash: &str, ext: &str) -> io::Result<PathBuf> {
    let name = format!("{hash}.{ext}");
    let shard = root.join(&hash[..3]);
    let default = shard.join(&name);
    if !plain(root, true)? {
        return Ok(default);
    }
    let mut found = None;
    if plain(&shard, true)? && plain(&default, false)? {
        found = Some(default.clone());
    }
    // Probe the exact filename in each bucket, never enumerate the pictures inside.
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !opaque(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let candidate = entry.path().join(&name);
        if plain(&entry.path(), true)? && plain(&candidate, false)? && found.replace(candidate).is_some() {
            return Err(conflict());
        }
    }
    Ok(found.unwrap_or(default))
}

fn verify(path: &Path, hash: &str, ext: &str) -> io::Result<()> {
    let mut head = Vec::new();
    fs::File::open(path)?.take(65_536).read_to_end(&mut head)?;
    if picture_type(&head) != Some(ext) || sha256_file(path, &|| false)?.0 != hash {
        return Err(conflict());
    }
    Ok(())
}

/// Retry an old-only rename, or validate a new-only replay. Never copy or replace.
pub fn relocate(root: &Path, hash: &str, ext: &str, old: &str, new: &str) -> io::Result<()> {
    let (_guard, current) = locked_path(root, hash, ext)?;
    let name = format!("{hash}.{ext}");
    let home = |relative: &str| -> io::Result<String> {
        let (id, file) = relative.split_once('/').ok_or_else(conflict)?;
        if !(opaque(id) || id == &hash[..3]) || file != name {
            return Err(conflict());
        }
        Ok(id.to_owned())
    };
    let source = root.join(home(old)?).join(&name);
    let dest = home(new)?;
    let target = root.join(&dest).join(&name);
    if current != source && current != target {
        return Err(conflict());
    }
    verify(&current, hash, ext)?;
    if current != target {
        ensure_directory(root, &dest)?;
        move_exclusive(&current, &target)?;
        if locate(root, hash, ext)? != target {
            return Err(conflict());
        }
        verify(&target, hash, ext)?;
    }
    Ok(())
}

#[cfg(windows)]
fn move_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| -> io::Result<Vec<u16>> {
        // Use the verbatim Windows path even for a not-yet-created long destination.
        let parent = fs::canonicalize(p.parent().ok_or_else(conflict)?)?;
        let path = parent.join(p.file_name().ok_or_else(conflict)?);
        Ok(path.as_os_str().encode_wide().chain([0]).collect())
    };
    let (a, b) = (wide(from)?, wide(to)?);
    // SAFETY: both UTF-16 buffers are terminated and live through the synchronous call.
    // Zero disables both MOVEFILE_REPLACE_EXISTING and MOVEFILE_COPY_ALLOWED.
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn move_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{c_char, CString};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn renameat2(fd: i32, from: *const c_char, dest_fd: i32, to: *const c_char, flags: u32) -> i32;
    }
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings live through the call. AT_FDCWD, RENAME_NOREPLACE.
    if unsafe { renameat2(-100, a.as_ptr(), -100, b.as_ptr(), 1) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn move_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture, test_support::test_dir};
    use sha2::{Digest, Sha256};

    fn sample() -> (PathBuf, String, String, String) {
        let root = test_dir("filing");
        let bytes = b"\xff\xd8\xffimage";
        let hash = hex::encode(Sha256::digest(bytes));
        let old = format!("{}/{hash}.jpg", &hash[..3]);
        let new = format!("{}/{hash}.jpg", "b".repeat(32));
        capture::write_part(&root, &hash, bytes, &|| {}).unwrap();
        assert_eq!(capture::place_part(&root, &hash, "jpg"), capture::Place::Linked);
        (root, hash, old, new)
    }

    #[test]
    fn wp0378_move_replay_and_recapture() {
        let (root, hash, old, new) = sample();
        relocate(&root, &hash, "jpg", &old, &new).unwrap();
        relocate(&root, &hash, "jpg", &old, &new).unwrap();
        relocate(&root, &hash, "jpg", &new, &new).unwrap();
        assert_eq!(resolve(&root, &hash, "jpg").unwrap(), root.join(&new));
        assert_eq!(capture::final_state(&root, &hash, "jpg").unwrap(), capture::FinalState::Equal);
        assert_eq!(capture::place_part(&root, &hash, "jpg"), capture::Place::AlreadyEqual);
        assert!(!root.join(&old).exists());
        relocate(&root, &hash, "jpg", &new, &old).unwrap();
        assert!(root.join(&old).is_file() && !root.join(&new).exists());
    }

    #[test]
    fn wp0378_refuse_ambiguous_mismatched_and_unsafe_moves() {
        let (root, hash, old, new) = sample();
        assert!(folder(&root, "../bad").is_err());
        assert!(relocate(&root, &hash, "jpg", &old, &format!("../{hash}.jpg")).is_err());
        assert!(relocate(&root, &hash, "jpg", &new, &new).is_err());
        assert!(relocate(&test_dir("empty"), &hash, "jpg", &old, &new).is_err());
        let target = root.join(&new);
        fs::create_dir(target.parent().unwrap()).unwrap();
        fs::write(&target, b"other").unwrap();
        assert!(relocate(&root, &hash, "jpg", &old, &new).is_err());
        assert_eq!(capture::place_part(&root, &hash, "jpg"), capture::Place::Conflict);
        assert_eq!(fs::read(&target).unwrap(), b"other");
        assert_eq!(fs::read(root.join(&old)).unwrap(), b"\xff\xd8\xffimage");
        let (root, hash, old, new) = sample();
        fs::write(root.join(&old), b"\xff\xd8\xffwrong").unwrap();
        assert!(relocate(&root, &hash, "jpg", &old, &new).is_err());
        assert!(!root.join(new).exists());
    }

    #[cfg(unix)]
    #[test]
    fn wp0378_refuse_linked_directory() {
        let (root, hash, old, new) = sample();
        let outside = test_dir("outside");
        std::os::unix::fs::symlink(&outside, root.join("b".repeat(32))).unwrap();
        assert!(relocate(&root, &hash, "jpg", &old, &new).is_err());
        assert!(root.join(old).exists());
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }
}
