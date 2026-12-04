//! WP-0361 decision standing-rule and A12: no string in voxvulgi_subjects' source holds a DELETE or
//! REMOVE statement (unlink, leaving a book, leaving a group and deleting a subject keep their rows),
//! and nothing writes an event, a placement or a "by date" mark (packet 6).

mod common;

use common::{has_word, literals, rs_files};
use std::fs;
use std::path::Path;

fn violations(src_dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    rs_files(src_dir, &mut files);
    let mut out = Vec::new();
    for file in files {
        let src = fs::read_to_string(&file).unwrap();
        for literal in literals(&src) {
            for word in ["DELETE", "REMOVE", "sb_event", "placement", "by_date"] {
                if has_word(&literal, word) {
                    out.push(format!("{}: {word} in {literal:?}", file.display()));
                }
            }
        }
    }
    out
}

#[test]
fn wp0361_no_delete_in_voxvulgi_subjects() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = violations(&src);
    assert!(found.is_empty(), "{found:#?}");
    // the scan finds a planted statement (a temp copy in the cargo target folder, left in place)
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let planted = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0361_no_delete_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&planted).unwrap();
    fs::write(planted.join("bad.rs"), "pub const X: &str = \"DELETE sb_book_item WHERE subject_id = $s;\";\npub const Y: &str = r#\"UPDATE sb_item SET placement = 1\"#;\n").unwrap();
    let found = violations(&planted);
    assert_eq!(found.len(), 2, "{found:#?}");
}
