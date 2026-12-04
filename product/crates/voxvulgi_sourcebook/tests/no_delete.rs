//! WP-0360 (decision standing-rule, A07): no Sourcebook crate source holds a DELETE or REMOVE
//! statement. An untag detaches its link row; a tag delete detaches every link and marks the tag.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// SurrealQL statements that remove records, tables, fields or indexes (the keyword in capitals,
/// as every statement of these crates is written, at the start of a statement).
fn offending(text: &str) -> Vec<String> {
    let upper = text;
    let mut found = Vec::new();
    for word in ["DELETE ", "REMOVE ", "DELETE\n", "REMOVE\n"] {
        let mut at = 0;
        while let Some(i) = upper[at..].find(word) {
            let start = at + i;
            // A statement keyword starts a statement: after a quote, a newline, ';' or '(' and spaces.
            let before = upper[..start].trim_end_matches(' ').chars().last();
            // ... and names what it removes (a table, a record, `FROM`, `ONLY`, a parameter).
            let target = upper[start + word.len()..].chars().next();
            let names = target.is_some_and(|c| c.is_alphabetic() || c == '$' || c == '⟨');
            if names && (matches!(before, Some('"') | Some('\n') | Some(';') | Some('(') | Some('{')) || start == 0) {
                found.push(text[start..(start + 40).min(text.len())].to_owned());
            }
            at = start + word.len();
        }
    }
    found
}

#[test]
fn wp0360_no_delete_or_remove_in_sourcebook_crates() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["voxvulgi_sourcebook", "voxvulgi_annotations", "voxvulgi_restore"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    assert!(files.len() > 10, "found {} source files", files.len());
    let mut bad = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for hit in offending(&text) {
            bad.push(format!("{}: {hit}", file.display()));
        }
    }
    assert!(bad.is_empty(), "DELETE or REMOVE statements: {bad:#?}");
    // The check itself finds a planted statement.
    assert_eq!(offending("let sql = \"DELETE library_item_tag WHERE item_id = $i;\";").len(), 1);
    assert_eq!(offending("x;\nREMOVE TABLE tag;").len(), 1);
    assert!(offending("// detach; never delete rows").is_empty());
}

/// WP-0361 (decision standing-rule): the subject crate joins the scan; unlink, leaving a book,
/// leaving a group and deleting a subject keep their rows.
#[test]
fn wp0361_no_delete_or_remove_in_sourcebook_crates() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut bad = Vec::new();
    for name in ["voxvulgi_sourcebook", "voxvulgi_annotations", "voxvulgi_restore", "voxvulgi_subjects"] {
        let mut files = Vec::new();
        sources(&crates.join(name).join("src"), &mut files);
        assert!(!files.is_empty(), "{name} has source files");
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap();
            bad.extend(offending(&text).into_iter().map(|hit| format!("{}: {hit}", file.display())));
        }
    }
    assert!(bad.is_empty(), "DELETE or REMOVE statements: {bad:#?}");
    assert_eq!(offending("const UNLINK: &str = \"DELETE sb_source_link WHERE subject_id = $s;\";").len(), 1);
}
