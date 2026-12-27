//! WP-0364 A23, A26, VV-0364-TD-026: every name voxvulgi_handoff creates is a scrape id
//! (`<64 hex>.<type>`, `<64 hex>.part`, `<64 hex>/`, `<64 hex>.json`, `<64 hex>.json.part`), and
//! no `rename` appears in the crate (final names only by hard_link or create_new).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use voxvulgi_handoff::{create_folder, folder_id, sha256_file, How, ListedPicture, Placed, PlacementList, Placer};

fn hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// True when `name` is one of the allowed shapes (`dir` tells a folder from a file).
fn allowed(name: &str, dir: bool) -> bool {
    if dir {
        return hex64(name);
    }
    if let Some(id) = name.strip_suffix(".json.part") {
        return hex64(id);
    }
    match name.split_once('.') {
        Some((id, ext)) => hex64(id) && (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        None => false,
    }
}

fn scan(root: &Path, out: &mut Vec<(String, bool)>) {
    for entry in fs::read_dir(root).unwrap().flatten() {
        let dir = entry.path().is_dir();
        out.push((entry.file_name().to_string_lossy().into_owned(), dir));
        if dir {
            scan(&entry.path(), out);
        }
    }
}

fn fresh(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // inside the cargo target folder; left in place (tests delete nothing)
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0364_handoff_{name}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wp0364_names_are_scrape_ids() {
    let dir = fresh("names");
    // library files named after people, events, dates and places
    let lib = dir.join("library").join("Mina 2026-12-03 Seoul fan event");
    fs::create_dir_all(&lib).unwrap();
    let sources: Vec<PathBuf> = (0..6u8)
        .map(|i| {
            let path = lib.join(format!("Mina_Seoul_{i}.{}", ["jpg", "PNG", "webp", "gif", "heic", "jpeg"][i as usize]));
            let mut bytes = match i {
                1 => vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
                2 => b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(),
                3 => b"GIF89a".to_vec(),
                4 => b"\0\0\0\x18ftypheic".to_vec(),
                _ => vec![0xFF, 0xD8, 0xFF, 0xE0],
            };
            bytes.extend(std::iter::repeat_n(i, 100 + i as usize));
            fs::write(&path, bytes).unwrap();
            path
        })
        .collect();
    let ids: Vec<String> = sources.iter().map(|p| sha256_file(p, &|| false).unwrap().0).collect();
    let id = folder_id(&ids);
    let root = dir.join("handoff");
    let folder = create_folder(&root, &id).unwrap();
    let placer = Placer::new();
    let copier = Placer::with_linker(|_, _| Err(io::Error::from_raw_os_error(17)));
    let mut pictures = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        let placed = if i % 2 == 0 { placer.place(source, &folder, None, false) } else { copier.place(source, &folder, Some(&ids[i]), true) };
        match placed {
            Placed::Placed { scrape_id, file_type, bytes, how } => {
                assert_eq!(scrape_id, ids[i]);
                assert_eq!(how, if i % 2 == 0 { How::Link } else { How::Copy });
                pictures.push(ListedPicture { scrape_id, file_type, bytes, how });
            }
            other => panic!("{other:?}"),
        }
    }
    // a rerun places nothing new
    for (i, source) in sources.iter().enumerate() {
        assert_eq!(placer.place(source, &folder, Some(&ids[i]), true), Placed::AlreadyThere { scrape_id: ids[i].clone() });
    }
    let list = PlacementList { v: 1, folder_id: id.clone(), made_at_ms: 1, pictures };
    assert!(list.write_once(&root).unwrap());
    assert!(!list.write_once(&root).unwrap());
    let mut names = Vec::new();
    scan(&root, &mut names);
    assert_eq!(names.len(), 1 + 1 + sources.len(), "{names:?}");
    for (name, dir) in &names {
        assert!(allowed(name, *dir), "not a scrape-id name: {name}");
        for word in ["Mina", "Seoul", "2026", "event"] {
            assert!(!name.contains(word), "{name}");
        }
    }
    // the shapes themselves
    let h = "0123456789abcdef".repeat(4);
    for good in [format!("{h}.jpg"), format!("{h}.part"), format!("{h}.json"), format!("{h}.json.part"), format!("{h}.webp")] {
        assert!(allowed(&good, false), "{good}");
    }
    assert!(allowed(&h, true));
    for bad in ["IMG_0001.jpg".to_string(), format!("{h}.JPG"), format!("{}.jpg", &h[..63]), format!("{h}"), "handoff".to_string(), format!("{h}.jpg.bak")] {
        assert!(!allowed(&bad, false), "{bad}");
    }
}

#[test]
fn wp0364_no_rename_in_crate() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    for entry in fs::read_dir(&src).unwrap().flatten() {
        let text = fs::read_to_string(entry.path()).unwrap();
        for needle in [["fs::", "rename"].concat(), ["rename", "("].concat()] {
            assert!(!text.contains(&needle), "{} uses {needle}", entry.path().display());
        }
        if entry.file_name() == "filing.rs" {
            // VV-SB-TD-003 permits a same-volume, no-replace move only for filing.
            assert_eq!(text.matches("MoveFileEx").count(), 2);
            assert!(text.contains("fn MoveFileExW(") && text.contains("MoveFileExW(a.as_ptr(), b.as_ptr(), 0)"));
            assert!(!text.contains("remove_file") && !text.contains("fs::copy"));
        } else {
            assert!(!text.contains("MoveFileEx"), "{} moves files", entry.path().display());
        }
        checked += 1;
    }
    assert!(checked >= 5, "read {checked} source files");
}
