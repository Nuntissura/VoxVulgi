use crate::subtitles::{SubtitleDocument, SUBTITLE_JSON_SCHEMA_VERSION};
use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

#[cfg(not(feature = "surreal_only"))]
#[path = "subtitle_tracks_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

// Version selection and three-file publication are one logical operation, but filesystem I/O
// must not run under AppDatabase writer admission. Serialize this narrow publication surface so
// concurrent editor saves cannot choose the same version while keeping DB permits short.
static SUBTITLE_VERSION_PUBLICATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrackRow {
    pub id: String,
    pub item_id: String,
    pub kind: String,
    pub lang: String,
    pub format: String,
    pub path: String,
    pub created_by: String,
    pub version: i64,
}

pub fn load_document_from_path(path: &Path) -> Result<SubtitleDocument> {
    let bytes = std::fs::read(path)?;
    let doc: SubtitleDocument = serde_json::from_slice(&bytes)?;
    if doc.schema_version != SUBTITLE_JSON_SCHEMA_VERSION {
        return Err(EngineError::InstallFailed(format!(
            "unsupported subtitle schema_version: {}",
            doc.schema_version
        )));
    }
    Ok(doc)
}

pub(crate) fn prepare_version_document(
    base: &SubtitleTrackRow,
    mut doc: SubtitleDocument,
) -> Result<SubtitleDocument> {
    if doc.schema_version != SUBTITLE_JSON_SCHEMA_VERSION {
        return Err(EngineError::InstallFailed(format!(
            "unsupported subtitle schema_version: {}",
            doc.schema_version
        )));
    }
    doc.kind = base.kind.clone();
    if doc.lang.trim().is_empty() {
        doc.lang = base.lang.clone();
    }
    Ok(doc)
}

pub(crate) fn lock_version_publication() -> std::sync::MutexGuard<'static, ()> {
    SUBTITLE_VERSION_PUBLICATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn export_document_srt(doc: &SubtitleDocument, out_path: &Path) -> Result<()> {
    let text = crate::subtitles::render_srt(doc)?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out_path, text)?;
    Ok(())
}

pub fn export_document_vtt(doc: &SubtitleDocument, out_path: &Path) -> Result<()> {
    let text = crate::subtitles::render_vtt(doc)?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out_path, text)?;
    Ok(())
}

pub(crate) fn versionless_stem(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    if let Some(pos) = stem.rfind(".v") {
        let suffix = &stem[(pos + 2)..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            return Some(stem[..pos].to_string());
        }
    }
    Some(stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versionless_stem_strips_trailing_version_suffix() {
        assert_eq!(
            versionless_stem(Path::new("source.v2.json")).as_deref(),
            Some("source")
        );
        assert_eq!(
            versionless_stem(Path::new("source.json")).as_deref(),
            Some("source")
        );
    }

}
