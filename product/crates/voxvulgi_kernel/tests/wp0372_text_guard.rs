//! WP-0372 source scan (VV-0372-TD-006, A04, A05): every Sourcebook planner stores its free text
//! through the kernel helper. The scan fails when
//! - a write statement merges or sets a bound object without `text_merge!` (`MERGE $r.fields`,
//!   `MERGE $fields`, `CONTENT $row` and the like),
//! - a file that builds conditional-commit rows (`"expected_rev":` and `"fields":` in one `json!`
//!   line) never calls `split_text`,
//! - a statement compares a stored fold (`name_fold = $`) without the guarded arm
//!   (`string::slice(`),
//! - a statement runs a string function over a stored note text without `<string>(text ?? '')`.
//!
//! Files that bind no free text are allowed by name with the reason.

use std::fs;
use std::path::{Path, PathBuf};

/// (crate/src-relative file, reason): bound objects here hold no free text.
const NO_TEXT: [(&str, &str); 4] = [
    ("voxvulgi_walks/src/rows.rs", "sb_walk and sb_cell hold no free text (VV-0363-TD-019)"),
    ("voxvulgi_restore/src/hashing.rs", "sb_meta:upkeep holds numbers"),
    ("voxvulgi_journal/src/binding.rs", "sb_meta:store holds a uuid and a number"),
    ("voxvulgi_kernel/src/text.rs", "the helper itself"),
];

fn crates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The text before the file's `#[cfg(test)]` module (tests may build raw rows on purpose).
fn product_part(text: &str) -> &str {
    text.find("#[cfg(test)]\nmod tests").or_else(|| text.find("#[cfg(test)]\r\nmod tests")).map_or(text, |at| &text[..at])
}

/// Problems of one source file (`name` is `<crate>/src/<path>` with forward slashes).
pub fn check_file(name: &str, text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if NO_TEXT.iter().any(|(file, _)| *file == name) {
        return problems;
    }
    let text = product_part(text);
    for bare in ["MERGE $r.fields RETURN", "MERGE $fields RETURN", "CONTENT $row RETURN", "CONTENT $r.fields RETURN", "SET $r.fields"] {
        if text.contains(bare) {
            problems.push(format!("{name}: `{bare}` writes a bound object without voxvulgi_kernel::text_merge!"));
        }
    }
    if text.lines().any(|l| l.contains("\"expected_rev\":") && l.contains("\"fields\":")) && !text.contains("split_text(") {
        problems.push(format!("{name}: builds commit rows without voxvulgi_kernel::text::split_text"));
    }
    for (i, line) in text.lines().enumerate() {
        if line.contains("name_fold = $") && !line.contains("string::slice(") {
            problems.push(format!("{name}:{}: a fold compare without the guarded arm (VV-0372-TD-005)", i + 1));
        }
        if line.contains("string::lowercase(text)") || line.contains("string::contains(text") {
            problems.push(format!("{name}:{}: a string function over stored text without <string>(text ?? '') (VV-0372-TD-010)", i + 1));
        }
    }
    problems
}

fn scan() -> Vec<String> {
    let root = crates_dir();
    let mut problems = Vec::new();
    let mut crates: Vec<PathBuf> = fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("src").is_dir()).collect();
    crates.sort();
    for dir in crates {
        let mut files = Vec::new();
        rs_files(&dir.join("src"), &mut files);
        for file in files {
            let name = file.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            problems.extend(check_file(&name, &fs::read_to_string(&file).unwrap()));
        }
    }
    problems
}

#[test]
fn wp0372_planners_bind_text_through_the_kernel_helper() {
    let problems = scan();
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn wp0372_scan_fails_planted_violations() {
    let planted = [
        ("x/src/a.rs", "pub const S: &str = \"FOR $r IN $rows { UPSERT type::record('t', $r.key) MERGE $r.fields RETURN NONE; };\";"),
        ("x/src/b.rs", "pub const S: &str = \"UPSERT type::record('sb_host', $key) CONTENT $row RETURN NONE;\";"),
        ("x/src/c.rs", "fn rows() { json!({\"key\": k, \"expected_rev\": 0, \"fields\": f}); }"),
        ("x/src/d.rs", "pub const S: &str = \"SELECT * FROM tag WHERE name_fold = $fold;\";"),
        ("x/src/e.rs", "pub const S: &str = \"SELECT VALUE id FROM sb_note WHERE string::contains(string::lowercase(text), $n);\";"),
    ];
    for (name, text) in planted {
        assert_eq!(check_file(name, text).len(), 1, "{name} is flagged");
    }
    let fine = "pub const S: &str = concat!(\"UPSERT x MERGE \", voxvulgi_kernel::text_merge!(), \" RETURN NONE;\"); fn r() { split_text(&mut f, &mut t); json!({\"expected_rev\": 0, \"fields\": f}); } \
        const F: &str = \"WHERE name_fold = string::slice($g, 1) OR name_fold = $f\";";
    assert!(check_file("x/src/f.rs", fine).is_empty());
    assert!(check_file("voxvulgi_walks/src/rows.rs", "MERGE $r.fields RETURN NONE; \"expected_rev\": 0, \"fields\": f").is_empty(), "allowed by name");
    assert!(check_file("x/src/g.rs", "fn a() {}\n#[cfg(test)]\nmod tests { const S: &str = \"MERGE $r.fields RETURN NONE;\"; }").is_empty(), "test modules may write raw rows");
}
