use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn atomic_write_text(path: &Path, text: &str) -> std::io::Result<()> {
    atomic_write_bytes(path, text.as_bytes())
}

pub(crate) fn atomic_write_private_text(path: &Path, text: &str) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    atomic_write_with_options(path, text.as_bytes(), &mut options)
}

pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_with_options(path, bytes, &mut OpenOptions::new())
}

fn atomic_write_with_options(path: &Path, bytes: &[u8], options: &mut OpenOptions) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "cannot atomically write path without parent: {}",
                path.display()
            ),
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let tmp_path = temp_sibling_path(path);
    let mut file = options.create_new(true).write(true).open(&tmp_path)?;
    let write_result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);

    let replace_result = write_result.and_then(|_| replace_file(&tmp_path, path));
    if replace_result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    replace_result?;
    let _ = sync_parent_dir(parent);
    Ok(())
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "tmp".to_string());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{file_name}.tmp-{stamp}-{counter}"))
}

#[cfg(unix)]
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::rename(src, dst)
}

#[cfg(windows)]
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::ffi::OsStr;
    use std::io::{Error, ErrorKind};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn verbatim_sibling(path: &Path) -> std::io::Result<PathBuf> {
        let parent = path.parent().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                format!("cannot replace path without parent: {}", path.display()),
            )
        })?;
        let file_name = path.file_name().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidInput,
                format!("cannot replace path without file name: {}", path.display()),
            )
        })?;
        Ok(std::fs::canonicalize(parent)?.join(file_name))
    }

    // Rust's filesystem calls accept extended-length Windows paths, but this helper invokes
    // MoveFileExW directly. Resolve the existing parent first so both sibling paths carry the
    // verbatim `\\?\` prefix and do not fall back to the legacy MAX_PATH boundary.
    let src = verbatim_sibling(src)?;
    let dst = verbatim_sibling(dst)?;
    let src_wide = wide(src.as_os_str());
    let dst_wide = wide(dst.as_os_str());
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    if dst.exists() {
        std::fs::remove_file(dst)?;
    }
    std::fs::rename(src, dst)
}

#[cfg(unix)]
fn sync_parent_dir(parent: &Path) -> std::io::Result<()> {
    let dir = std::fs::File::open(parent)?;
    dir.sync_all()
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_text_overwrites_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.txt");

        atomic_write_text(&path, "first\n").expect("write first");
        atomic_write_text(&path, "second\n").expect("write second");

        let contents = std::fs::read_to_string(&path).expect("read");
        assert_eq!(contents, "second\n");
    }

    #[test]
    fn atomic_write_text_does_not_leave_tmp_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.txt");

        atomic_write_text(&path, "value\n").expect("write");

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["config.txt".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn atomic_write_text_supports_extended_length_windows_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut parent = dir.path().to_path_buf();
        for index in 0..6 {
            parent.push(format!("extended_length_segment_{index:02}_abcdefghij"));
        }
        std::fs::create_dir_all(&parent).expect("long parent");
        let path = parent.join("atomic_receipt.json");
        assert!(path.to_string_lossy().encode_utf16().count() >= 260);

        atomic_write_text(&path, "first\n").expect("initial long-path write");
        atomic_write_text(&path, "second\n").expect("replacement long-path write");

        assert_eq!(std::fs::read_to_string(path).expect("read"), "second\n");
    }
}
