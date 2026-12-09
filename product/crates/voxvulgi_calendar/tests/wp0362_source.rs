//! WP-0362 (VV-0362-TD-001, TD-054; A06; standing rule): voxvulgi_calendar names no engine,
//! journal, restore, sourcebook or calendar_io crate and no network code (the notes reader's checks
//! are in voxvulgi_calendar_io's tests); no DELETE or REMOVE statement; files are removed only by `attach.rs`
//! (its own staging names) and renamed only by the notes setting; no age is computed or filtered
//! in any Sourcebook crate.

use std::fs;
use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Code lines only (doc and line comments dropped), and the part before `#[cfg(test)]`.
fn code(text: &str) -> String {
    text.split("#[cfg(test)]").next().unwrap_or_default().lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

fn sources(crate_name: &str) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rs_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(crate_name).join("src"), &mut files);
    files.sort();
    files.into_iter().map(|p| { let t = fs::read_to_string(&p).unwrap(); (p, t) }).collect()
}

/// SurrealQL statements that remove records, tables, fields or indexes.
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

/// Identifiers that would compute or filter an age.
fn age_words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map(str::to_ascii_lowercase)
        .filter(|w| w == "age" || w == "ages" || w.starts_with("age_") || w.ends_with("_age") || w.contains("_age_") || w.contains("years_old") || w.contains("birth_year"))
        .collect()
}

#[test]
fn wp0362_calendar_has_no_network_engine_delete_or_age() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: Vec<&str> = manifest.split("[dependencies]").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split(['=', ' ']).next().unwrap()).collect();
    assert_eq!(deps, ["voxvulgi_kernel", "voxvulgi_annotations", "voxvulgi_subjects", "voxvulgi_adopt", "voxvulgi_handoff", "serde", "serde_json", "sha2", "hex"]);
    assert!(!manifest.contains("[features]") && !manifest.contains("build ="));
    let files = sources("voxvulgi_calendar");
    assert!(files.len() >= 13, "{} files", files.len());
    for (path, text) in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = code(text);
        for word in ["reqwest", "hyper", "ureq", "TcpStream", "UdpSocket", "std::net", "std::process", "Command::new", "voxvulgi_engine", "voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook", "voxvulgi_calendar_io"] {
            assert!(!text.contains(word), "{name} names {word}");
        }
        assert!(offending(&text).is_empty(), "{name}: {:?}", offending(&text));
        if name != "attach.rs" {
            assert!(!text.contains("remove_file") && !text.contains("remove_dir"), "{name}: only attach.rs removes (its own staging names)");
        }
        if name != "commands.rs" {
            assert!(!text.contains("fs::rename"), "{name}: only the notes setting is renamed into place");
        }
        if name == "vault.rs" {
            for call in ["File::create", "OpenOptions", "fs::write", "rename", "remove", "create_dir", "hard_link", "copy("] {
                assert!(!text.contains(call), "vault.rs calls {call}");
            }
        }
        for table in ["library_item", "media_source_identity", "subscription", "sb_book_item", "sb_capture", "sb_subject"] {
            for verb in ["UPSERT", "UPDATE", "CREATE", "INSERT", "RELATE"] {
                assert!(!text.contains(&format!("{verb} {table}")), "{name} writes {table}");
            }
        }
    }
    assert_eq!(offending("let sql = \"DELETE sb_event WHERE x = $y;\";").len(), 1);
    assert_eq!(age_words("let age_years = today - birth;").len(), 1);
    assert!(age_words("page_answer message image stage").is_empty());
    // A06: no age computed or filtered in any Sourcebook crate. Durations of files and previews
    // (a check's age in ms, a tile part's age) are not a person's age: listed by file and word.
    let durations: [(&str, &str); 3] = [("voxvulgi_adopt/src/commands.rs", "age"), ("voxvulgi_tiles/src/index.rs", "age"), ("voxvulgi_tiles/src/index.rs", "part_max_age")];
    let mut found = Vec::new();
    for crate_name in ["voxvulgi_kernel", "voxvulgi_annotations", "voxvulgi_subjects", "voxvulgi_adopt", "voxvulgi_handoff", "voxvulgi_calendar", "voxvulgi_calendar_io", "voxvulgi_journal", "voxvulgi_sourcebook", "voxvulgi_restore", "voxvulgi_tiles", "voxvulgi_sourcebook_host", "vv", "voxvulgi_walks"] {
        for (path, text) in sources(crate_name) {
            let rel = path.to_string_lossy().replace(char::from(92), "/");
            for word in age_words(&code(&text)) {
                let allowed = durations.iter().any(|(file, w)| rel.ends_with(file) && *w == word) || word.starts_with("part_max_age");
                if !allowed {
                    found.push(format!("{rel}: {word}"));
                }
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}
