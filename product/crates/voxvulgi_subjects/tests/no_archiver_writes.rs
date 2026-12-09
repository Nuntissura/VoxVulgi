//! WP-0361 A15 (decision archiver-reads, proof 1): no SQL text of any Sourcebook crate
//! (voxvulgi_subjects, voxvulgi_sourcebook, voxvulgi_annotations, voxvulgi_restore and the host)
//! holds UPDATE, UPSERT, CREATE, INSERT, RELATE, DELETE or REMOVE together with the name of a
//! subscription, membership, provider, archiver or library table. Product source only: `src/`
//! files, without test files (`*test*`) and without the `#[cfg(test)]` part of a file (fixture
//! seeds of store tests write engine-shaped rows into in-memory test servers only).

mod common;

use common::{has_word, literals, rs_files};
use std::fs;
use std::path::{Path, PathBuf};

const WRITES: [&str; 7] = ["UPDATE", "UPSERT", "CREATE", "INSERT", "RELATE", "DELETE", "REMOVE"];
const TABLES: [&str; 15] = [
    "youtube_subscription",
    "instagram_subscription",
    "tiktok_subscription",
    "image_subscription",
    "youtube_subscription_group",
    "youtube_subscription_group_member",
    "youtube_subscription_archive_member",
    "media_source_membership",
    "media_source_association",
    "media_source_identity",
    "provider_subscription_item",
    "media_provider_metadata",
    "media_title_override",
    "playlist_exclusion",
    "library_item",
];

fn product_source(file: &Path) -> Option<String> {
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    if name.contains("test") {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    Some(match text.find("#[cfg(test)]") {
        Some(at) => text[..at].to_owned(),
        None => text,
    })
}

fn violations(src_dirs: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for dir in src_dirs {
        let mut files = Vec::new();
        rs_files(dir, &mut files);
        for file in files {
            let Some(src) = product_source(&file) else { continue };
            for literal in literals(&src) {
                let upper = literal.to_uppercase();
                let write = WRITES.iter().find(|w| has_word(&upper, w));
                let table = TABLES.iter().find(|t| has_word(&literal, t));
                if let (Some(write), Some(table)) = (write, table) {
                    out.push(format!("{}: {write} with {table} in {literal:?}", file.display()));
                }
            }
        }
    }
    out
}

#[test]
fn wp0361_no_write_to_archiver_tables() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let dirs: Vec<PathBuf> = ["voxvulgi_subjects", "voxvulgi_sourcebook", "voxvulgi_annotations", "voxvulgi_restore", "voxvulgi_sourcebook_host", "voxvulgi_walks"]
        .iter()
        .map(|c| crates.join(c).join("src"))
        .collect();
    for dir in &dirs {
        assert!(dir.is_dir(), "{}", dir.display());
    }
    let found = violations(&dirs);
    assert!(found.is_empty(), "{found:#?}");
    // voxvulgi_subjects reads the archiver tables (the scan sees its SELECTs and passes them)
    let archiver = fs::read_to_string(crates.join("voxvulgi_subjects/src/archiver.rs")).unwrap();
    assert!(literals(&archiver).iter().any(|l| l.contains("FROM media_source_membership")));
    // a planted write is found, in either case, and library_item_tag is not library_item
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let planted = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0361_archiver_writes_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&planted).unwrap();
    fs::write(
        planted.join("bad.rs"),
        "pub const A: &str = \"UPDATE media_source_membership SET x = 1;\";\npub const B: &str = \"upsert type::record('library_item', $k) MERGE $f;\";\npub const C: &str = \"UPSERT type::record('library_item_tag', $k) MERGE $f;\";\npub const D: &str = \"SELECT * FROM youtube_subscription;\";\n",
    )
    .unwrap();
    let found = violations(&[planted]);
    assert_eq!(found.len(), 2, "{found:#?}");
}
