//! Crate boundary (VV-0357-TD-011, VV-0356-TD-003/004): no build script, no engine dependency,
//! no third-party dependency.

use std::path::Path;

#[test]
fn manifest_has_no_build_script_engine_or_dependencies() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap().replace("\r\n", "\n");
    assert!(!manifest.contains("voxvulgi_engine"), "the tile crate must not name the engine");
    assert!(!dir.join("build.rs").exists(), "no build script");
    let mut section = String::new();
    for line in manifest.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        if line.starts_with('[') {
            section = line.to_owned();
            assert!(!section.contains("dependencies"), "no dependency section allowed: {section}");
            continue;
        }
        if section == "[package]" {
            assert!(!line.starts_with("build"), "no build key: {line}");
        }
    }
}

#[test]
fn sources_name_no_engine_and_write_no_database() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(src).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for forbidden in ["voxvulgi_engine", "desktop_ensure_thumbnail_path", "set_library_thumbnail_path", "lock_trial_work", "serde"] {
            assert!(!text.contains(forbidden), "{} names {forbidden}", entry.path().display());
        }
    }
}
