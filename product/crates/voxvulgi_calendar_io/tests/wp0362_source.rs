//! WP-0362 (VV-0362-TD-023, TD-054; A16; standing rule): voxvulgi_calendar_io names no engine,
//! journal, restore or sourcebook crate and no network code; the notes reader (`vault.rs`) has no
//! write, rename, remove or create call; no DELETE or REMOVE statement; nothing is removed, and the
//! only rename is the notes setting's (`commands::save_notes_folder`).

use std::fs;
use std::path::{Path, PathBuf};

fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out: Vec<(String, String)> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).filter(|p: &PathBuf| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), fs::read_to_string(&p).unwrap())).collect();
    out.sort();
    out
}

fn code(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

fn offending(text: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for word in ["DELETE ", "REMOVE ", "DELETE\n", "REMOVE\n"] {
        for (at, _) in text.match_indices(word) {
            let rest = text[at + word.len()..].trim_start();
            if rest.starts_with(|c: char| c.is_ascii_lowercase() || c == '$') || ["FROM", "ONLY", "TABLE", "FIELD", "INDEX"].iter().any(|w| rest.starts_with(w)) {
                bad.push(format!("{word}{}", &rest[..rest.len().min(40)]));
            }
        }
    }
    bad
}

#[test]
fn wp0362_calendar_io_has_no_network_engine_delete_or_vault_write() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest.split("[dependencies]").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split(['=', ' ']).next().unwrap()).collect();
    for forbidden in ["voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_engine", "reqwest", "hyper", "ureq", "chrono"] {
        assert!(!deps.iter().any(|d| d.starts_with(forbidden)), "names {forbidden}");
    }
    assert!(deps.contains(&"voxvulgi_calendar"));
    let files = sources();
    assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["commands.rs", "import.rs", "lib.rs", "vault.rs"]);
    for (name, text) in &files {
        let text = code(text);
        for word in ["reqwest", "hyper", "ureq", "TcpStream", "UdpSocket", "std::net", "std::process", "Command::new", "voxvulgi_engine", "voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook"] {
            assert!(!text.contains(word), "{name} names {word}");
        }
        assert!(offending(&text).is_empty(), "{name}: {:?}", offending(&text));
        assert!(!text.contains("remove_file") && !text.contains("remove_dir"), "{name} removes a file");
        if name != "commands.rs" {
            assert!(!text.contains("fs::rename") && !text.contains("OpenOptions"), "{name}: only the notes setting is written");
        }
        if name == "vault.rs" {
            for call in ["File::create", "OpenOptions", "fs::write", "rename", "remove", "create_dir", "hard_link", "copy("] {
                assert!(!text.contains(call), "vault.rs calls {call}");
            }
        }
    }
    assert_eq!(offending("let sql = \"DELETE sb_event WHERE x = $y;\";").len(), 1);
}
