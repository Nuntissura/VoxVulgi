//! File work of the cache: atomic tile writes, reads, and guarded deletes (VV-0357-TD-012,
//! TD-015).

use std::{
    fs::{self, Metadata},
    io,
    path::{Path, PathBuf},
};

use crate::TileKey;

pub(crate) const PART_SUFFIX: &str = ".part";

/// Writes `<dir>/<name>.part` and renames it to `<dir>/<name>`; on any failure the `.part`
/// file is removed and no tile appears.
pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let part = dir.join(format!("{name}{PART_SUFFIX}"));
    let result = fs::write(&part, bytes).and_then(|()| fs::rename(&part, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

pub(crate) fn read_tile(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// True for a junction, mount point, symbolic link or any other reparse point.
pub(crate) fn is_reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

/// The ordinary folder `<root>/<sub>`, or `None` when it is missing, a file or a reparse point.
pub(crate) fn plain_folder(root: &Path, sub: &str) -> Option<PathBuf> {
    let folder = root.join(sub);
    let metadata = fs::symlink_metadata(&folder).ok()?;
    (metadata.is_dir() && !is_reparse(&metadata)).then_some(folder)
}

/// Deletes one tile by file name: only an exact tile name, only in its own fan-out folder, and
/// never through a reparse point. Returns the bytes removed.
pub(crate) fn delete_tile(root: &Path, name: &str) -> io::Result<u64> {
    let refuse = |reason: &str| io::Error::new(io::ErrorKind::InvalidInput, reason.to_owned());
    let key = TileKey::from_file_name(name).ok_or_else(|| refuse("not a tile name"))?;
    let folder = plain_folder(root, &key.folder()).ok_or_else(|| refuse("tile folder is not a plain folder"))?;
    let path = folder.join(name);
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(refuse("not a plain tile file"));
    }
    fs::remove_file(&path)?;
    Ok(metadata.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vv_tiles_disk_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn parts(dir: &Path) -> usize {
        fs::read_dir(dir).map_or(0, |entries| {
            entries.flatten().filter(|entry| entry.file_name().to_string_lossy().ends_with(PART_SUFFIX)).count()
        })
    }

    #[test]
    fn atomic_write_leaves_no_part_on_success_or_failure() {
        let dir = temp("atomic");
        write_atomic(&dir.join("ab"), "x.t480.00000000.jpg", b"jpeg").unwrap();
        assert_eq!(fs::read(dir.join("ab").join("x.t480.00000000.jpg")).unwrap(), b"jpeg");
        assert_eq!(parts(&dir.join("ab")), 0);
        // The rename fails when a folder holds the tile's name.
        fs::create_dir_all(dir.join("ab").join("y.t480.00000000.jpg")).unwrap();
        assert!(write_atomic(&dir.join("ab"), "y.t480.00000000.jpg", b"jpeg").is_err());
        assert_eq!(parts(&dir.join("ab")), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_refuses_non_tiles_and_wrong_folders() {
        let root = temp("delete");
        let key = TileKey::parse("item1", "t480", "00000000").unwrap();
        write_atomic(&root.join(key.folder()), &key.file_name(), b"jpeg").unwrap();
        fs::write(root.join(key.folder()).join("holiday.jpg"), b"photo").unwrap();
        let other = if key.folder() == "00" { "01" } else { "00" };
        write_atomic(&root.join(other), &key.file_name(), b"jpeg").unwrap();
        assert!(delete_tile(&root, "holiday.jpg").is_err());
        assert_eq!(delete_tile(&root, &key.file_name()).unwrap(), 4);
        assert!(root.join(key.folder()).join("holiday.jpg").exists());
        assert!(root.join(other).join(key.file_name()).exists());
        let _ = fs::remove_dir_all(root);
    }
}
