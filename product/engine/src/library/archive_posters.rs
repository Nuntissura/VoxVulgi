use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{bounded_storage_inspection, thumbnail_cache_path};
use crate::paths::AppPaths;

const MAX_POSTER_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) fn archive_poster_path(paths: &AppPaths, item_id: &str) -> PathBuf {
    let key = hex::encode(Sha256::digest(item_id.as_bytes()));
    paths
        .base_dir
        .join("archive_posters")
        .join(format!("{key}.jpg"))
}

fn read_poster(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > MAX_POSTER_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    file.take(MAX_POSTER_BYTES + 1).read_to_end(&mut bytes)?;
    let jpeg = bytes.starts_with(&[0xff, 0xd8, 0xff]) && bytes.ends_with(&[0xff, 0xd9]);
    Ok((jpeg && bytes.len() as u64 <= MAX_POSTER_BYTES).then_some(bytes))
}

pub(crate) fn valid_poster(path: &Path) -> bool {
    read_poster(path).is_ok_and(|bytes| bytes.is_some())
}

/// Keep each row's own poster when available. A shared physical file supplies a fallback for
/// its other rows. This runs before the reservation and does not render or download anything.
pub(crate) fn preserve_archive_posters(
    paths: &AppPaths,
    rows: &[(&str, Option<&str>)],
    external_media: bool,
) -> Result<(), String> {
    let mut missing = Vec::new();
    let mut shared = None;
    for (id, recorded) in rows {
        let archive = archive_poster_path(paths, id);
        let cached = thumbnail_cache_path(paths, id);
        let error =
            |details: io::Error| format!("Could not preserve the archive poster: {details}");
        let existing = read_poster(&archive).map_err(error)?;
        let mut bytes = read_poster(&cached).map_err(error)?;
        if bytes.is_none() {
            if let Some(recorded) = recorded
                .map(PathBuf::from)
                .filter(|path| path != &cached && path != &archive)
            {
                if external_media
                    || crate::surreal_desktop_localization::localization_profile_file(
                        paths,
                        &recorded.to_string_lossy(),
                    )
                    .is_ok()
                {
                    bytes = bounded_storage_inspection(move || read_poster(&recorded))
                        .map_err(|_| {
                            "Could not read the recorded poster before deleting the video"
                        })?
                        .map_err(error)?;
                }
            }
        }
        if let Some(bytes) = bytes {
            crate::persistence::atomic_write_bytes(&archive, &bytes).map_err(error)?;
            shared.get_or_insert(bytes);
        } else if let Some(bytes) = existing {
            shared.get_or_insert(bytes);
        } else {
            missing.push(archive);
        }
    }
    if let Some(bytes) = shared {
        for path in missing {
            crate::persistence::atomic_write_bytes(&path, &bytes).map_err(|error| {
                format!("Could not preserve the shared archive poster: {error}")
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0396_posters_survive_cache_clear_for_all_rows_of_the_file() {
        let root = tempfile::tempdir().unwrap();
        let paths =
            AppPaths::managed_for_test(root.path().join("profile"), root.path().join("runtime"));
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9];
        let own = [0xff, 0xd8, 0xff, 0xe1, 0xff, 0xd9];
        let cache = thumbnail_cache_path(&paths, "first");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(cache, jpeg).unwrap();
        fs::write(thumbnail_cache_path(&paths, "second"), [0; 22]).unwrap();
        fs::write(thumbnail_cache_path(&paths, "third"), own).unwrap();

        preserve_archive_posters(
            &paths,
            &[("first", None), ("second", None), ("third", None)],
            false,
        )
        .unwrap();
        super::super::clear_thumbnail_cache(&paths).unwrap();
        assert_eq!(
            fs::read(archive_poster_path(&paths, "first")).unwrap(),
            jpeg
        );
        assert_eq!(
            fs::read(archive_poster_path(&paths, "second")).unwrap(),
            jpeg
        );
        assert_eq!(fs::read(archive_poster_path(&paths, "third")).unwrap(), own);
        assert_eq!(
            super::super::thumbnail_cache_status(&paths)
                .unwrap()
                .total_files,
            0
        );
    }
}
