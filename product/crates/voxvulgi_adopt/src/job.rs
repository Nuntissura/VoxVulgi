//! Job resolution and the format "scrape job lists v1" (VV-0365-TD-006).

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxvulgi_kernel::SbError;

use crate::fs::JobFs;

/// The three folders of an old job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Kept,
    Rejects,
    Small,
}

impl Lane {
    pub const ALL: [Lane; 3] = [Lane::Kept, Lane::Rejects, Lane::Small];

    pub fn as_str(self) -> &'static str {
        match self {
            Lane::Kept => "kept",
            Lane::Rejects => "rejects",
            Lane::Small => "small",
        }
    }

    pub fn parse(text: &str) -> Option<Lane> {
        Lane::ALL.into_iter().find(|l| l.as_str() == text)
    }

    /// The folder of the lane, relative to the task folder.
    pub fn folder(self) -> &'static str {
        match self {
            Lane::Kept => "intake/accepted",
            Lane::Rejects => "intake/accepted/operator_rejects",
            Lane::Small => "intake/supplemental_sub1080_unique_images",
        }
    }
}

/// Where the lists, the roster and the three folders of one old job are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLayout {
    pub task_dir: PathBuf,
    pub task_id: String,
    pub media_items: PathBuf,
    pub sub1080: Option<PathBuf>,
    pub roster: Option<PathBuf>,
    pub folders: [(Lane, PathBuf); 3],
    /// The chosen folder was the task folder's parent (the report names the child it used).
    pub used_child: bool,
}

const MEDIA_ITEMS_SUFFIX: &str = ".media_items.jsonl";
const SUB1080_SUFFIX: &str = ".supplemental_sub1080_unique_images.jsonl";
const ROSTER_SUFFIX: &str = "_fansite_registry.json";

fn refused(message: &str) -> SbError {
    SbError::invalid_input(message)
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

/// Lowercased, `/`-separated, without a `\\?\` prefix, for "inside" checks.
fn normal(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let text = text.strip_prefix("//?/").unwrap_or(&text).to_owned();
    text.trim_end_matches('/').to_owned()
}

fn inside(path: &Path, root: &Path) -> bool {
    let (p, r) = (normal(path), normal(root));
    !r.is_empty() && (p == r || p.starts_with(&format!("{r}/")))
}

fn is_task_dir(fs: &dyn JobFs, dir: &Path) -> bool {
    fs.list_files(&dir.join("intake")).is_ok() && fs.list_files(&dir.join("logs")).is_ok()
}

/// Accepts the task folder holding `intake/` and `logs/`, or its parent when that holds exactly one
/// `task_*` child with both. Refuses, with a sentence, a path that is not an existing absolute
/// folder, a UNC path, a drive root, a folder inside the app data or the Sourcebook data folder,
/// or one without `intake/accepted`.
pub fn resolve_job(fs: &dyn JobFs, chosen: &Path, app_data: &Path, data_root: &Path) -> Result<JobLayout, SbError> {
    let text = chosen.to_string_lossy();
    if text.trim().is_empty() || !chosen.is_absolute() {
        return Err(refused("Choose the full path of the old job's folder."));
    }
    if text.starts_with(r"\\") && !text.starts_with(r"\\?\") || text.starts_with(r"\\?\UNC\") || text.starts_with("//") {
        return Err(refused("Choose a folder on a local disk; network paths are not read."));
    }
    let mut parts = chosen.components().filter(|c| !matches!(c, Component::Prefix(_) | Component::RootDir | Component::CurDir));
    if parts.next().is_none() {
        return Err(refused("Choose the old job's folder, not a whole disk."));
    }
    if inside(chosen, app_data) || inside(chosen, data_root) {
        return Err(refused("Choose the old job's folder; VoxVulgi's own folders are not read."));
    }
    if fs.list_files(chosen).is_err() {
        return Err(refused("That folder does not exist or cannot be read; choose the old job's folder."));
    }
    let (task_dir, used_child) = if is_task_dir(fs, chosen) {
        (chosen.to_path_buf(), false)
    } else {
        let children: Vec<String> = fs.list_dirs(chosen).unwrap_or_default().into_iter()
            .filter(|n| n.starts_with("task_") && is_task_dir(fs, &chosen.join(n)))
            .collect();
        match children.as_slice() {
            [one] => (chosen.join(one), true),
            [] => return Err(refused("This folder is not an old job: it has no intake and logs folders.")),
            _ => return Err(refused("This folder holds more than one job; choose one task folder.")),
        }
    };
    if fs.list_files(&join_rel(&task_dir, Lane::Kept.folder())).is_err() {
        return Err(refused("This old job has no intake/accepted folder; choose another folder."));
    }
    let (logs, _) = fs.list_files(&task_dir.join("logs")).map_err(|_| refused("The old job's logs folder cannot be read."))?;
    let media: Vec<&str> = logs.iter().map(|f| f.name.as_str()).filter(|n| n.ends_with(MEDIA_ITEMS_SUFFIX)).collect();
    let media_items = match media.as_slice() {
        [one] => task_dir.join("logs").join(one),
        [] => return Err(refused("The old job has no list of media items (logs/*.media_items.jsonl).")),
        _ => return Err(refused("The old job has more than one list of media items; choose another folder.")),
    };
    let sub: Vec<&str> = logs.iter().map(|f| f.name.as_str()).filter(|n| n.ends_with(SUB1080_SUFFIX)).collect();
    let sub1080 = (sub.len() == 1).then(|| task_dir.join("logs").join(sub[0]));
    let notes = task_dir.join("assistant_workspace").join("notes");
    let roster = fs.list_files(&notes).ok().and_then(|(files, _)| {
        let found: Vec<&str> = files.iter().map(|f| f.name.as_str()).filter(|n| n.ends_with(ROSTER_SUFFIX)).collect();
        (found.len() == 1).then(|| notes.join(found[0]))
    });
    let folder_name = task_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let task_id = media[0].strip_suffix(MEDIA_ITEMS_SUFFIX).filter(|t| !t.is_empty()).unwrap_or(&folder_name).to_owned();
    let folders = Lane::ALL.map(|lane| (lane, join_rel(&task_dir, lane.folder())));
    Ok(JobLayout { task_dir, task_id, media_items, sub1080, roster, folders, used_child })
}
