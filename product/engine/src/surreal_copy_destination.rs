use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(windows)]
pub(crate) fn isolated_smb_output(profile: &Path, requested: &Path) -> Result<PathBuf, String> {
    use std::path::Prefix;
    use std::io::{Read, Write};

    let failure = || "Expected a dedicated VoxVulgi SMB test folder bound to this copied profile".to_owned();
    let root = requested.canonicalize().map_err(|_| failure())?;
    let mut parts = root.components();
    let is_unc = matches!(parts.next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)));
    let exact_leaf = root.file_name().and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("voxvulgi_nas_test_"))
        .and_then(|name| Uuid::parse_str(name).ok())
        .is_some();
    if !requested.is_absolute() || !is_unc || !exact_leaf || root.parent().is_none()
        || requested.file_name() != root.file_name()
    {
        return Err(failure());
    }
    exact_directory(&root).map_err(|_| failure())?;
    let owner = root.join("voxvulgi_copy_owner.txt");
    let identity = hex::encode(Sha256::digest(profile.as_os_str().as_encoded_bytes()));
    if owner.exists() {
        let metadata = fs::symlink_metadata(&owner).map_err(|_| failure())?;
        use std::os::windows::fs::MetadataExt;
        if !metadata.is_file()
            || metadata.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(failure());
        }
        let mut previous = String::new();
        fs::File::open(&owner).map_err(|_| failure())?.take(65)
            .read_to_string(&mut previous).map_err(|_| failure())?;
        if previous != identity { return Err(failure()); }
    } else {
        if fs::read_dir(&root).map_err(|_| failure())?.next().is_some() { return Err(failure()); }
        let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&owner).map_err(|_| failure())?;
        file.write_all(identity.as_bytes()).and_then(|()| file.sync_all()).map_err(|_| failure())?;
    }
    Ok(root)
}

#[derive(Deserialize)]
struct DestinationFields {
    output_dir: Option<String>,
    output_subdir: Option<String>,
    destination_resolution: Option<StoredDestination>,
}

#[derive(Deserialize)]
struct StoredDestination {
    requested_dir: String,
    actual_dir: String,
    attempt_no: u32,
}

pub(crate) fn copied_destination_binding(
    params_json: &str,
    attempt: u32,
) -> Result<Option<String>, &'static str> {
    let fields: DestinationFields = serde_json::from_str(params_json).map_err(|_| "invalid_parameters")?;
    if fields.output_subdir.is_some() {
        return Err("explicit_output");
    }
    let Some(output) = fields.output_dir.as_deref().map(str::trim) else {
        return if fields.destination_resolution.is_none() { Ok(None) } else { Err("explicit_output") };
    };
    if attempt == 0 || !absolute_directory_name(output) {
        return Err("explicit_output");
    }
    if let Some(previous) = fields.destination_resolution {
        if previous.attempt_no == 0 || previous.attempt_no > attempt
            || !absolute_directory_name(&previous.requested_dir)
            || !absolute_directory_name(&previous.actual_dir)
            || (previous.attempt_no == attempt && previous.requested_dir != output)
        {
            return Err("explicit_output");
        }
    }
    Ok(Some(hex::encode(Sha256::digest(params_json.as_bytes()))))
}

fn absolute_directory_name(name: &str) -> bool {
    let path = Path::new(name);
    !name.is_empty() && !name.contains('\0') && path.is_absolute()
        && path.components().any(|part| matches!(part, Component::Normal(_)))
        && path.components().all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
}

pub(crate) struct CopiedDestination {
    job_id: Uuid,
}

impl CopiedDestination {
    pub(crate) fn bind(job_id: &str, attempt: i64, params_json: &str, digest: &str) -> Result<Self, String> {
        let invalid = || "Copied destination does not match the current worker ticket".to_owned();
        let id = Uuid::parse_str(job_id).map_err(|_| invalid())?;
        if id.to_string() != job_id {
            return Err(invalid());
        }
        let attempt = u32::try_from(attempt).map_err(|_| invalid())?;
        let expected = copied_destination_binding(params_json, attempt).map_err(|_| invalid())?;
        if expected.as_deref() != Some(digest) {
            return Err(invalid());
        }
        Ok(Self { job_id: id })
    }

    pub(crate) fn output_dir(&self, worker_media: &Path) -> Result<PathBuf, String> {
        let invalid = || "Copied destination must stay inside the isolated worker output".to_owned();
        isolated_child_directory(worker_media, &self.job_id.to_string()).map_err(|_| invalid())
    }
}

pub(crate) fn isolated_child_directory(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "expected an isolated directory name"));
    }
    let parent = exact_directory(parent)?;
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    exact_directory(&path)
}

/// Removes only this job's own `.download_<id>.<uuid>.part` staging files from its output folder.
pub(crate) fn clear_completed_direct_transfer_partials(directory: &Path, job_id: &str) -> std::io::Result<()> {
    let Ok(id) = Uuid::parse_str(job_id) else { return Ok(()); };
    if id.to_string() != job_id { return Ok(()); }
    let directory = exact_directory(directory)?;
    let prefix = format!(".download_{}.", &job_id[..8]);
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let staging_id = name.to_str().and_then(|name| name.strip_prefix(&prefix))
            .and_then(|name| name.strip_suffix(".part")).and_then(|name| Uuid::parse_str(name).ok());
        if staging_id.is_some() && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn exact_directory(path: &Path) -> std::io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let redirected = {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let redirected = metadata.file_type().is_symlink();
    if redirected || !metadata.is_dir() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "expected an ordinary directory"));
    }
    let resolved = path.canonicalize()?;
    if resolved != path {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "directory resolves outside its assigned path"));
    }
    Ok(resolved)
}
