//! Path identity helpers for stored library and library-root paths (WP-0354 MT-03).
//! Moved verbatim from `library.rs` and `video_libraries.rs`, which re-export them. These are
//! deliberately separate from `media_cleanup::normalize_path_key` and
//! `root_rebind::root_components`; the three normalisers differ and must not be merged.
#[cfg(test)]
use std::path::Path;
use crate::{EngineError, Result};
use std::path::PathBuf;

fn path_key(value: &str) -> String {
    let mut normalized = value
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase();
    if let Some(stripped) = normalized.strip_prefix("//?/") {
        normalized = stripped.to_string();
    }
    normalized
}

pub(crate) fn path_is_under_root(path: &str, root: &str) -> bool {
    let path = path_key(path);
    let root = path_key(root);
    path == root || path.starts_with(&format!("{root}/"))
}

pub(crate) fn replace_root_prefix(path: &str, source_root: &str, target_root: &str) -> String {
    let normalized_path = path.replace('\\', "/");
    let normalized_source = source_root
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let normalized_target = target_root
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let path_key = normalized_path.to_lowercase();
    let source_key = normalized_source.to_lowercase();
    if path_key == source_key {
        return normalized_target;
    }
    if let Some(relative) = normalized_path.get(normalized_source.len()..) {
        return format!("{}{}", normalized_target, relative);
    }
    normalized_path
}

pub(crate) fn normalize_library_root(raw: String) -> Result<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "video library root cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(EngineError::InstallFailed(
            "video library root contains invalid characters".to_string(),
        ));
    }
    let mut path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        path = std::env::current_dir()?.join(path);
    }
    Ok(path.canonicalize().unwrap_or(path))
}

// WP-0354 MT-03 N0: characterisation (golden-vector) tests for the library path helpers.
// Every expected value records what the code returns today. They pin behaviour so the stored
// NAS path strings keep comparing the same way; they are not a statement of what is correct.
#[cfg(test)]
mod path_identity_golden_tests {
    use super::*;

    #[test]
    fn path_key_golden_vectors() {
        let vectors: &[(&str, &str)] = &[
            // The five textual forms of the same NAS share found in the operator's data.
            (r"\\?\UNC\MIR\home\Video\x.mkv", "unc/mir/home/video/x.mkv"),
            (r"\\?\UNC\mir\home\Video\x.mkv", "unc/mir/home/video/x.mkv"),
            (r"\\MIR\home\Video\x.mkv", "//mir/home/video/x.mkv"),
            (r"\\mir\home\Video\x.mkv", "//mir/home/video/x.mkv"),
            (r"Z:\Video\4K Video\x.mkv", "z:/video/4k video/x.mkv"),
            // Verbatim drive forms and forward-slash forms.
            (r"\\?\D:\a\b", "d:/a/b"),
            ("D:/a/b", "d:/a/b"),
            (r"\\?\Z:\Video\x.mkv", "z:/video/x.mkv"),
            ("//?/UNC/MIR/home/Video/x.mkv", "unc/mir/home/video/x.mkv"),
            // Trailing separators.
            (r"D:\a\b\", "d:/a/b"),
            ("D:/a/b//", "d:/a/b"),
            (r"D:\A\B\/\", "d:/a/b"),
            (r"\\MIR\home\Video\", "//mir/home/video"),
            (r"\\?\UNC\MIR\home\Video\", "unc/mir/home/video"),
            // Mixed case.
            (r"\\MiR\HoMe\VIDEO\X.MKV", "//mir/home/video/x.mkv"),
            (r"z:\VIDEO\4k video\X.Mkv", "z:/video/4k video/x.mkv"),
            // Non-ASCII file names.
            (
                r"Z:\Video\ÉCOLE Ünïcode\한국어 ファイル.MKV",
                "z:/video/école ünïcode/한국어 ファイル.mkv",
            ),
            (
                r"\\?\UNC\MIR\home\Video\아이유 (IU) – Ёлка.mkv",
                "unc/mir/home/video/아이유 (iu) – ёлка.mkv",
            ),
            // Edge forms.
            ("", ""),
            ("/", ""),
            (r"\\", ""),
            (r"\\?\", "//?"),
            (" D:\\a ", " d:/a "),
            (r"\\?\\\?\D:\a", "//?/d:/a"),
        ];
        for (input, expected) in vectors {
            assert_eq!(path_key(input), *expected, "path_key({input:?})");
        }
    }

    #[test]
    fn path_is_under_root_golden_vectors() {
        let vectors: &[(&str, &str, bool)] = &[
            // Same textual family, server-name case differs.
            (r"\\MIR\home\Video\x.mkv", r"\\mir\home\Video", true),
            (r"\\mir\home\Video\x.mkv", r"\\MIR\home\Video\", true),
            (r"\\?\UNC\MIR\home\Video\x.mkv", r"\\?\UNC\mir\home\Video", true),
            (r"\\?\UNC\mir\home\Video\x.mkv", r"\\?\UNC\MIR\home\Video\", true),
            // Device-UNC and plain-UNC forms of one share do not match each other.
            (r"\\?\UNC\MIR\home\Video\x.mkv", r"\\MIR\home\Video", false),
            (r"\\MIR\home\Video\x.mkv", r"\\?\UNC\MIR\home\Video", false),
            // Mapped drive against itself and against the UNC forms.
            (r"Z:\Video\4K Video\x.mkv", r"Z:\Video", true),
            (r"Z:\Video\4K Video\x.mkv", r"z:/video/4K VIDEO/", true),
            (r"Z:\Video\4K Video\x.mkv", r"\\MIR\home\Video", false),
            (r"\\?\UNC\MIR\home\Video\x.mkv", r"Z:\Video", false),
            // Verbatim drive against plain drive.
            (r"\\?\D:\a\b", "D:/a", true),
            (r"\\?\D:\a\b", "D:/a/b", true),
            ("D:/a/b", r"\\?\D:\a\b\", true),
            ("D:/a", r"\\?\D:\a\b", false),
            // A sibling that only shares a textual prefix is not under the root.
            (r"\\MIR\home\Video2\x.mkv", r"\\MIR\home\Video", false),
            (r"\\?\UNC\MIR\home\Video2\x.mkv", r"\\?\UNC\MIR\home\Video", false),
            (r"Z:\Video2\x.mkv", r"Z:\Video", false),
            (r"D:\a\bc", r"D:\a\b", false),
            // Root equals path; trailing separators on either side.
            (r"\\MIR\home\Video", r"\\MIR\home\Video", true),
            (r"\\MIR\home\Video\", r"\\mir\HOME\video", true),
            // Non-ASCII components fold with Unicode lowercase.
            (r"Z:\Video\ÉCOLE\한국어.mkv", r"z:\video\école", true),
            (r"Z:\Video\한국어\파일.mkv", r"Z:\Video\한국", false),
            // Empty and separator-only roots.
            (r"\\MIR\home\Video\x.mkv", "", true),
            (r"\\MIR\home\Video\x.mkv", "/", true),
            (r"Z:\Video\x.mkv", "", false),
            ("", "", true),
        ];
        for (path, root, expected) in vectors {
            assert_eq!(
                path_is_under_root(path, root),
                *expected,
                "path_is_under_root({path:?}, {root:?})"
            );
        }
    }

    #[test]
    fn replace_root_prefix_golden_vectors() {
        let vectors: &[(&str, &str, &str, &str)] = &[
            // UNC root moved to the mapped drive and back; output always uses forward slashes.
            (
                r"\\MIR\home\Video\Chan\x.mkv",
                r"\\MIR\home\Video",
                r"Z:\Video",
                "Z:/Video/Chan/x.mkv",
            ),
            (
                r"Z:\Video\4K Video\x.mkv",
                r"Z:\Video\",
                r"\\MIR\home\Video\",
                "//MIR/home/Video/4K Video/x.mkv",
            ),
            // Server-name case differs between path and source root; the remainder keeps its case.
            (
                r"\\mir\home\Video\Chan\X.mkv",
                r"\\MIR\home\Video",
                r"Z:\Video",
                "Z:/Video/Chan/X.mkv",
            ),
            (r"z:\video\x.mkv", r"Z:\Video", r"Y:\New", "Y:/New/x.mkv"),
            // Path equals the source root (case-insensitive) and with a trailing separator.
            (r"\\mir\HOME\video", r"\\MIR\home\Video", r"Z:\Video\", "Z:/Video"),
            (r"\\mir\HOME\video\", r"\\MIR\home\Video", r"Z:\Video\", "Z:/Video/"),
            // Device-UNC on both sides.
            (
                r"\\?\UNC\MIR\home\Video\x.mkv",
                r"\\?\UNC\mir\home\Video",
                r"\\?\UNC\MIR\home\Archive",
                "//?/UNC/MIR/home/Archive/x.mkv",
            ),
            // Device-UNC path against a plain-UNC source root.
            (
                r"\\?\UNC\MIR\home\Video\x.mkv",
                r"\\MIR\home\Video",
                r"Z:\Video",
                "Z:/Video/Video/x.mkv",
            ),
            // Verbatim drive path against a plain drive source root.
            (r"\\?\D:\a\b\c.mkv", r"D:\a\b", r"E:\t", "E:/t/a/b/c.mkv"),
            // A sibling that only shares a textual prefix.
            (
                r"\\MIR\home\Video2\x.mkv",
                r"\\MIR\home\Video",
                r"Z:\Video",
                "Z:/Video2/x.mkv",
            ),
            // A path that is not under the source root at all.
            ("D:/other/long/path.mkv", r"Z:\Video", r"Z:\New", "Z:/New/long/path.mkv"),
            // A path shorter than the source root is returned with forward slashes only.
            (r"D:\a", r"\\MIR\home\Video", "Z:/t", "D:/a"),
            // Non-ASCII file names.
            (
                r"Z:\Video\한국어\파일.mkv",
                r"Z:\Video",
                r"\\MIR\home\Video",
                "//MIR/home/Video/한국어/파일.mkv",
            ),
            (r"Z:\Vidéo\x.mkv", r"Z:\Video", r"Y:\T", "Y:/To/x.mkv"),
            (r"Z:\Vidéo\x.mkv", "Z:/Vide", r"Y:\T", "Z:/Vidéo/x.mkv"),
            // Empty source root.
            (r"D:\a\b", "", r"Z:\t", "Z:/tD:/a/b"),
        ];
        for (path, source_root, target_root, expected) in vectors {
            assert_eq!(
                replace_root_prefix(path, source_root, target_root),
                *expected,
                "replace_root_prefix({path:?}, {source_root:?}, {target_root:?})"
            );
        }
    }
}

// WP-0354 MT-03 N0: characterisation (golden-vector) tests for `normalize_library_root`.
// Every expected value records what the code returns today. All inputs are local temp paths;
// nothing here names a network share because the function canonicalizes its input.
#[cfg(test)]
mod normalize_library_root_golden_tests {
    use super::*;

    fn text(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }

    #[test]
    fn normalize_library_root_rejects_empty_blank_and_nul() {
        for raw in ["", "   ", "\t\r\n"] {
            let error = normalize_library_root(raw.to_string()).expect_err("empty root");
            assert_eq!(
                error.to_string(),
                EngineError::InstallFailed("video library root cannot be empty".to_string())
                    .to_string(),
                "normalize_library_root({raw:?})"
            );
        }
        let error = normalize_library_root("D:\\a\0b".to_string()).expect_err("nul root");
        assert_eq!(
            error.to_string(),
            EngineError::InstallFailed(
                "video library root contains invalid characters".to_string()
            )
            .to_string()
        );
    }

    #[test]
    fn normalize_library_root_keeps_a_missing_absolute_path_exactly_as_typed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = text(dir.path());
        for suffix in [
            r"\missing_root",
            r"\Missing Root\4K Video",
            r"\missing_root\",
            r"\MiXeD\Case\",
            r"\한국어 ファイル\Ünïcode",
            "/forward/slash/missing",
        ] {
            let raw = format!("{base}{suffix}");
            assert_eq!(
                normalize_library_root(raw.clone()).expect("missing absolute"),
                PathBuf::from(&raw),
                "normalize_library_root({raw:?})"
            );
            assert_eq!(
                text(&normalize_library_root(raw.clone()).expect("missing absolute")),
                raw,
                "a missing root keeps its exact text"
            );
        }
        // Surrounding whitespace is trimmed before anything else.
        let raw = format!("{base}\\missing_root");
        assert_eq!(
            text(&normalize_library_root(format!("  {raw}\t ")).expect("trimmed")),
            raw
        );
    }

    #[test]
    fn normalize_library_root_canonicalizes_an_existing_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let existing = dir.path().join("Existing Root 한국어");
        std::fs::create_dir_all(&existing).expect("existing root");
        let canonical = existing.canonicalize().expect("canonical");
        let raw = text(&existing);

        for input in [
            raw.clone(),
            format!("{raw}\\"),
            format!("  {raw}  "),
            raw.replace('\\', "/"),
            raw.to_uppercase(),
            raw.to_lowercase(),
        ] {
            assert_eq!(
                normalize_library_root(input.clone()).expect("existing root"),
                canonical,
                "normalize_library_root({input:?})"
            );
        }
        #[cfg(windows)]
        {
            let normalized = text(&normalize_library_root(raw.clone()).expect("existing root"));
            assert!(
                normalized.starts_with(r"\\?\"),
                "an existing root is stored in the verbatim form: {normalized}"
            );
            assert!(normalized.ends_with(r"\Existing Root 한국어"));
            // The verbatim form is a fixed point.
            assert_eq!(
                text(&normalize_library_root(normalized.clone()).expect("verbatim root")),
                normalized
            );
        }
    }

    #[test]
    fn normalize_library_root_resolves_a_relative_path_against_the_current_directory() {
        let relative = "wp0354_missing_relative_root_fixture\\Sub Dir";
        let expected = std::env::current_dir().expect("cwd").join(relative);
        assert!(!expected.exists(), "fixture path must not exist");
        assert_eq!(
            normalize_library_root(relative.to_string()).expect("relative root"),
            expected
        );
    }
}
