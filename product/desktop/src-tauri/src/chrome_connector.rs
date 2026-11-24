//! Explicit export of the shipped, credential-free Chrome connector. No browser interaction.
use std::io::Write;
use std::path::{Path, PathBuf};

const FILES: &[(&str, &str)] = &[
    ("manifest.json", include_str!("../resources/chrome_youtube_connector/manifest.json")),
    ("popup.html", include_str!("../resources/chrome_youtube_connector/popup.html")),
    ("popup.css", include_str!("../resources/chrome_youtube_connector/popup.css")),
    ("popup.js", include_str!("../resources/chrome_youtube_connector/popup.js")),
    ("cookies.js", include_str!("../resources/chrome_youtube_connector/cookies.js")),
    ("README.md", include_str!("../resources/chrome_youtube_connector/README.md")),
];

#[derive(Debug, serde::Serialize)]
pub(crate) struct ExportReceipt {
    pub path: String,
    pub file_count: usize,
}

pub(crate) fn export(parent: &str) -> Result<ExportReceipt, String> {
    if parent.is_empty() || parent.len() > 4096 || parent.contains('\0') {
        return Err("Connector parent folder must be a nonempty path of at most 4096 bytes.".into());
    }
    let parent = Path::new(parent);
    if !parent.is_absolute() || !parent.is_dir() {
        return Err("Choose an existing absolute parent folder.".into());
    }
    let parent = parent.canonicalize().map_err(|_| "Could not resolve the chosen folder.")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "System clock is unavailable.")?.as_nanos();
    let mut created: Option<PathBuf> = None;
    for attempt in 0..100 {
        let path = parent.join(format!("voxvulgi_chrome_connector_{stamp}_{attempt}"));
        match std::fs::create_dir(&path) {
            Ok(()) => { created = Some(path); break; }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Could not create the connector folder.".into()),
        }
    }
    let path = created.ok_or("Could not allocate a new connector folder.")?;
    for (name, content) in FILES {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(path.join(name)).map_err(|_| "Could not write the new connector folder; existing files were not replaced.")?;
        file.write_all(content.as_bytes()).map_err(|_| "Connector export was incomplete; choose another folder and retry.")?;
        file.sync_all().map_err(|_| "Connector export could not be flushed; retry the export.")?;
    }
    Ok(ExportReceipt { path: path.to_string_lossy().into_owned(), file_count: FILES.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0339_connector_exports_exact_embedded_files_without_overwrite() {
        let parent = std::env::temp_dir().join(format!("vv_wp0339_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&parent).unwrap();
        let sentinel = parent.join("manifest.json");
        std::fs::write(&sentinel, "existing").unwrap();
        let first = export(parent.to_str().unwrap()).unwrap();
        let second = export(parent.to_str().unwrap()).unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "existing");
        for receipt in [first, second] {
            assert_eq!(receipt.file_count, FILES.len());
            assert_eq!(std::fs::read_dir(&receipt.path).unwrap().count(), FILES.len());
            for (name, content) in FILES {
                assert_eq!(std::fs::read(Path::new(&receipt.path).join(name)).unwrap(), content.as_bytes());
            }
        }
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn wp0339_connector_refuses_missing_or_relative_parent() {
        assert!(export("relative_folder").is_err());
        assert!(export("").is_err());
        assert!(export(&"a".repeat(4097)).is_err());
        assert!(export("C:\\invalid\0path").is_err());
        assert!(export(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()).to_str().unwrap()).is_err());
    }
}
