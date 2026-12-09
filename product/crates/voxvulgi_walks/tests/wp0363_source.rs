//! WP-0363 A11, A13 and A43 (source tests of voxvulgi_walks): no DELETE or REMOVE statement; no
//! write verb outside the one conditional commit on sb_walk and sb_cell, none with an archiver
//! table; no statement names a subscription or job table; only the tables of the interface; the
//! schema is additive; no network crate or code that opens a socket or a file; the manifest holds
//! exactly the interface's dependencies.

use std::path::{Path, PathBuf};

const WRITES: [&str; 5] = ["UPDATE", "UPSERT", "CREATE", "INSERT", "RELATE"];
const ARCHIVER: [&str; 15] = [
    "youtube_subscription", "instagram_subscription", "tiktok_subscription", "image_subscription", "youtube_subscription_group", "youtube_subscription_group_member",
    "youtube_subscription_archive_member", "media_source_membership", "media_source_association", "media_source_identity", "provider_subscription_item",
    "media_provider_metadata", "media_title_override", "playlist_exclusion", "library_item",
];
const SUBSCRIPTION_OR_JOB: [&str; 8] = [
    "youtube_subscription", "instagram_subscription", "tiktok_subscription", "image_subscription", "youtube_subscription_group", "youtube_subscription_group_member",
    "youtube_subscription_archive_member", "job",
];
/// The tables the crate's own statements may name: sb_walk and sb_cell, the link rows the depth
/// read takes per group, the archiver tables it reads, and the seven tables the agent reads (agent.rs) name.
const TABLES: [&str; 14] = ["sb_walk", "sb_cell", "sb_source_link", "media_source_membership", "media_source_identity", "provider_subscription_item", "library_item", "sb_subject", "sb_source", "sb_event", "sb_event_subject", "sb_book_item", "sb_placement", "sb_item"];

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn sources() -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = std::fs::read_dir(src_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect();
    out.sort();
    out
}

/// The string literals of a Rust source (comments skipped; escapes kept as written).
fn literals(src: &str) -> Vec<String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' if b.get(i + 2) == Some(&b'\'') || (b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'')) => i += 3,
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                out.push(src[i + 1..j.min(b.len())].to_owned());
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    out
}

fn has_word(text: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back().is_none_or(|c| !is_word(c));
        let after = text[at + word.len()..].chars().next().is_none_or(|c| !is_word(c));
        before && after
    })
}

/// Table names a statement names after FROM (or FROM ONLY) or in type::record('…').
fn tables_named(statement: &str) -> Vec<String> {
    let mut out = Vec::new();
    for marker in ["FROM ", "type::record('"] {
        for (at, _) in statement.match_indices(marker) {
            let rest = &statement[at + marker.len()..];
            let name: String = rest.strip_prefix("ONLY ").unwrap_or(rest).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            let rest = rest.strip_prefix("ONLY ").unwrap_or(rest);
            if !name.is_empty() && !rest[name.len()..].starts_with("::") {
                out.push(name);
            }
        }
    }
    out
}

#[test]
fn wp0363_walks_statements() {
    let files = sources();
    assert!(files.len() >= 9, "{}", files.len());
    let mut statements = 0;
    for (file, text) in &files {
        assert!(!text.contains("#[cfg(test)]"), "no test part in {}", file.display());
        for literal in literals(text) {
            let upper = literal.to_uppercase();
            assert!(!has_word(&upper, "DELETE") && !has_word(&upper, "REMOVE") && !has_word(&upper, "DROP"), "{}: {literal:?}", file.display());
            for t in SUBSCRIPTION_OR_JOB {
                assert!(!has_word(&literal, t), "{}: names {t}: {literal:?}", file.display());
            }
            let writes: Vec<&&str> = WRITES.iter().filter(|w| has_word(&literal, w)).collect();
            if !writes.is_empty() {
                assert_eq!(literal, voxvulgi_walks::WALKS_COMMIT_SQL, "{}: the only write is the conditional commit", file.display());
                assert!(!ARCHIVER.iter().any(|t| has_word(&literal, t)));
            }
            if literal.contains("SELECT") || literal.contains("DEFINE") || !writes.is_empty() {
                statements += 1;
                for table in tables_named(&literal) {
                    assert!(TABLES.contains(&table.as_str()), "{}: names table {table}: {literal:?}", file.display());
                }
            }
        }
    }
    assert!(statements >= 8, "{statements}");
    // the planners name only sb_walk and sb_cell
    let rows = std::fs::read_to_string(src_dir().join("rows.rs")).unwrap();
    let table_words: Vec<String> = literals(&rows).into_iter().filter(|l| l.starts_with("sb_")).collect();
    assert!(table_words.iter().all(|t| t == "sb_walk" || t == "sb_cell"), "{table_words:?}");
    // the commit is the house conditional commit and the schema is additive
    let sql = voxvulgi_walks::WALKS_COMMIT_SQL;
    assert!(sql.starts_with("LET $current = $rows.map(") && sql.contains("IF $current == $rows.map(|$r| $r.expected_rev)") && sql.ends_with("RETURN $current;"));
    assert!(!sql.contains("BEGIN") && !sql.contains("COMMIT TRANSACTION") && !sql.contains("THROW"));
    assert_eq!(voxvulgi_walks::WALK_SCHEMA.len(), 2);
    for statement in voxvulgi_walks::WALK_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement) && !statement.contains("CONCURRENTLY") && statement.starts_with("DEFINE TABLE IF NOT EXISTS sb_"), "{statement}");
    }
    for statement in [voxvulgi_walks::WALK_MEMBERS_SQL, voxvulgi_walks::ITEM_STATES_SQL, voxvulgi_walks::ITEM_STATES_TEXT_SQL, voxvulgi_walks::LIBRARY_STATUS_SQL] {
        for line in statement.lines() {
            assert!(line.starts_with("SELECT VALUE ") || line.starts_with("LET $sid_uuid = <uuid>$sid;"), "{line}");
        }
    }
}

#[test]
fn wp0363_walks_no_network_no_files_no_age() {
    for (file, text) in sources() {
        for banned in ["std::net", "TcpStream", "UdpSocket", "TcpListener", "reqwest", "hyper", "ureq", "tokio", "std::fs", "File::", "OpenOptions", "std::process", "Command::new", "std::env"] {
            assert!(!text.contains(banned), "{} holds {banned}", file.display());
        }
    }
    let manifest = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap().replace("\r\n", "\n");
    let deps: Vec<String> = manifest
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .lines()
        .filter(|l| l.contains('='))
        .map(|l| l.split('=').next().unwrap().trim().to_owned())
        .collect();
    assert_eq!(deps, ["voxvulgi_kernel", "voxvulgi_annotations", "voxvulgi_subjects", "voxvulgi_calendar", "serde", "serde_json", "sha2", "hex"]);
    for absent in ["[features]", "[dev-dependencies]", "[build-dependencies]", "build ="] {
        assert!(!manifest.contains(absent), "{absent}");
    }
    assert!(!Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs").exists());
    assert!(manifest.contains("publish = false") && manifest.contains("version.workspace = true") && manifest.contains("edition.workspace = true"));
}
