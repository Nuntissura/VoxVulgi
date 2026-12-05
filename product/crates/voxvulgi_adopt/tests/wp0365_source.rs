//! WP-0365 (A16, VV-0365-TD-037; standing rule): voxvulgi_adopt has no network code or HTTP
//! dependency, names no engine, journal, restore or sourcebook crate, holds no DELETE or REMOVE
//! statement and writes no archiver or library table; its only file removal is the `.part` of its
//! own placement, through voxvulgi_handoff.

use std::fs;
use std::path::{Path, PathBuf};

fn sources() -> Vec<(PathBuf, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out: Vec<(PathBuf, String)> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| { let text = fs::read_to_string(&p).unwrap(); (p, text) }).collect();
    out.sort();
    out
}

/// SurrealQL statements that remove records, tables, fields or indexes (as the sourcebook test).
fn offending(text: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for word in ["DELETE ", "REMOVE ", "DELETE\n", "REMOVE\n"] {
        for (at, _) in text.match_indices(word) {
            let rest = text[at + word.len()..].trim_start();
            let line = text[..at].rsplit('\n').next().unwrap_or_default();
            if line.trim_start().starts_with("//") {
                continue;
            }
            if rest.starts_with(|c: char| c.is_ascii_lowercase() || c == '$') || rest.starts_with("FROM") || rest.starts_with("ONLY") || rest.starts_with("TABLE") || rest.starts_with("FIELD") || rest.starts_with("INDEX") {
                bad.push(format!("{word}{}", &rest[..rest.len().min(40)]));
            }
        }
    }
    bad
}

#[test]
fn wp0365_adopt_has_no_network_engine_or_delete() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest.split("[dependencies]").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split(['=', ' ']).next().unwrap()).collect();
    assert_eq!(deps, ["voxvulgi_kernel", "voxvulgi_annotations", "voxvulgi_handoff", "voxvulgi_subjects", "serde", "serde_json", "sha2", "hex"]);
    assert!(!manifest.contains("[features]") && !manifest.contains("build ="));
    for (path, text) in sources() {
        // code only: doc comments may name the crates this one never depends on
        let text: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for word in ["reqwest", "hyper", "ureq", "TcpStream", "UdpSocket", "std::net", "http://", "https://", "std::process", "Command::new", "voxvulgi_engine", "voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook"] {
            assert!(!text.contains(word), "{path:?} names {word}");
        }
        assert!(offending(&text).is_empty(), "{path:?}: {:?}", offending(&text));
        assert!(!text.contains("remove_file") && !text.contains("remove_dir") && !text.contains("fs::rename") && !text.contains("OpenOptions"), "{path:?}: no file removal, rename or open for writing here");
        for table in ["library_item", "library_download_lineage", "media_source_identity", "subscription", "library_item_tag"] {
            for verb in ["UPSERT", "UPDATE", "CREATE", "INSERT", "RELATE"] {
                assert!(!text.contains(&format!("{verb} {table}")), "{path:?} writes {table}");
            }
        }
    }
    assert_eq!(offending("let sql = \"DELETE sb_capture WHERE batch_id = $b;\";").len(), 1);
    assert!(offending("// never DELETE rows").is_empty());
}
