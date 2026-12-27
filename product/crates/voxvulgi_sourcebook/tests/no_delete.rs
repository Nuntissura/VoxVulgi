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

/// The one source file that may name such statements: the kernel's schema check, whose own tests
/// list the statements it refuses.
const REFUSED_STATEMENT_FIXTURES: &str = "voxvulgi_kernel/src/schema.rs";

/// Every crate folder under `crates` with a `src` (name, src).
fn crate_sources(crates: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(crates).unwrap().flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().join("src")))
        .filter(|(_, src)| src.is_dir())
        .collect();
    out.sort();
    out
}

/// DELETE or REMOVE statements in the sources of every crate under `crates`, but for the one
/// fixtures file.
fn workspace_hits(crates: &Path) -> Vec<String> {
    let mut bad = Vec::new();
    for (name, src) in crate_sources(crates) {
        let mut files = Vec::new();
        sources(&src, &mut files);
        for file in &files {
            let inside = format!("{name}/{}", file.strip_prefix(&src).map_or_else(|_| file.display().to_string(), |p| format!("src/{}", p.display()).replace('\\', "/")));
            if inside == REFUSED_STATEMENT_FIXTURES {
                continue;
            }
            let text = std::fs::read_to_string(file).unwrap();
            bad.extend(offending(&text).into_iter().map(|hit| format!("{inside}: {hit}")));
        }
    }
    bad
}

/// WP-0373 (decision standing-rule, A07): the scan covers the `src` of every crate of the
/// workspace, so a new crate (the toolbox was the first to be missed) is covered without being
/// named here. A day counter of an earlier day stays; nothing deletes it.
#[test]
fn wp0373_no_delete_or_remove_in_any_workspace_crate() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let names: Vec<String> = crate_sources(&crates).into_iter().map(|(n, _)| n).collect();
    for name in ["voxvulgi_toolbox", "voxvulgi_pages", "voxvulgi_budget", "voxvulgi_sourcebook_host", "voxvulgi_walks", "voxvulgi_gates", "voxvulgi_adopt", "voxvulgi_calendar", "voxvulgi_journal", "voxvulgi_kernel", "vv"] {
        assert!(names.iter().any(|n| n == name), "{name} is scanned: {names:?}");
    }
    assert!(names.len() >= 18, "{names:?}");
    let bad = workspace_hits(&crates);
    assert!(bad.is_empty(), "DELETE or REMOVE statements: {bad:#?}");
    // the fixtures file exists and is the reason for its exception
    let fixtures = std::fs::read_to_string(crates.join(REFUSED_STATEMENT_FIXTURES)).unwrap();
    assert!(!offending(&fixtures).is_empty(), "{REFUSED_STATEMENT_FIXTURES} no longer needs its exception");
    // the scan finds a statement planted in a crate nobody named (a copy in the cargo target folder, left in place)
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let planted = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0373_no_delete_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(planted.join("some_new_crate").join("src")).unwrap();
    std::fs::create_dir_all(planted.join("voxvulgi_kernel").join("src")).unwrap();
    let statement = "pub const PRUNE: &str = \"IF $x { DELETE sb_meta WHERE kind = 'toolbox_day' AND day < $d RETURN NONE; };\";\n";
    std::fs::write(planted.join("some_new_crate").join("src").join("budget.rs"), statement).unwrap();
    std::fs::write(planted.join("voxvulgi_kernel").join("src").join("schema.rs"), statement).unwrap();
    std::fs::write(planted.join("voxvulgi_kernel").join("src").join("other.rs"), statement).unwrap();
    let found = workspace_hits(&planted);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert!(found[0].starts_with("some_new_crate/src/budget.rs: DELETE sb_meta") && found[1].starts_with("voxvulgi_kernel/src/other.rs: DELETE sb_meta"), "{found:#?}");
}
