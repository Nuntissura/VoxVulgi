use super::*;

/// The engine's extension lists and kind rule order, read from its source (the engine file is
/// not edited; the copies in voxvulgi_sourcebook cannot drift silently).
#[test]
fn wp0359_kind_rule_matches_engine_source() {
    let engine = include_str!("../../../../engine/src/surreal_desktop_library.rs").replace("\r\n", "\n");
    let list = |name: &str| -> Vec<String> {
        let start = engine.find(&format!("const {name}: &[&str] = &[")).unwrap_or_else(|| panic!("{name} missing"));
        let text = &engine[start..];
        let text = &text[text.find("= &[").unwrap() + 4..text.find("];").unwrap()];
        text.split(',').map(|s| s.trim().trim_matches('"').to_owned()).filter(|s| !s.is_empty()).collect()
    };
    assert_eq!(list("IMAGE_EXTENSIONS"), IMAGE_EXTENSIONS);
    assert_eq!(list("AUDIO_EXTENSIONS"), AUDIO_EXTENSIONS);
    assert_eq!(list("VIDEO_EXTENSIONS"), VIDEO_EXTENSIONS);
    let rule = &engine[engine.find("fn media_kind(item: &PulledItem)").unwrap()..];
    let rule = &rule[..rule.find("\n}\n").unwrap()];
    let expected = [
        "if has_extension(path, IMAGE_EXTENSIONS) {", "\"image\"",
        "} else if has_extension(path, AUDIO_EXTENSIONS) {", "\"audio\"",
        "} else if item.has_dimensions || item.has_video_codec || has_extension(path, VIDEO_EXTENSIONS) {", "\"video\"",
        "} else if item.has_audio_codec {", "\"audio\"",
        "} else {", "\"other\"",
    ];
    let mut at = 0;
    for marker in expected {
        let found = rule[at..].find(marker).unwrap_or_else(|| panic!("kind rule changed near {marker}"));
        at += found + marker.len();
    }
    let has = engine.find("fn has_extension(path: &str, extensions: &[&str]) -> bool {").unwrap();
    assert!(engine[has..].starts_with("fn has_extension(path: &str, extensions: &[&str]) -> bool {\n    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)))"));
    // The copy behaves as the rule reads.
    assert_eq!(media_kind("a/b.JPG", true, true, true), Kind::Image);
    assert_eq!(media_kind("a/b.mp3", true, true, true), Kind::Audio);
    assert_eq!(media_kind("a/b.bin", true, false, false), Kind::Video);
    assert_eq!(media_kind("a/b.bin", false, true, false), Kind::Video);
    assert_eq!(media_kind("a/b.webm", false, false, false), Kind::Video);
    assert_eq!(media_kind("a/b.bin", false, false, true), Kind::Audio);
    assert_eq!(media_kind("a/b.srt", false, false, false), Kind::Other);
    assert_eq!(media_kind("noext", false, false, false), Kind::Other);
}

#[test]
fn wp0359_census_waits_for_pages() {
    // Before any page answered: the census waits (bounded by first_wait).
    let pages = Arc::new(PageActivity::default());
    let started = Instant::now();
    pages.wait_idle(Instant::now(), Duration::from_millis(100));
    assert!(started.elapsed() >= Duration::from_millis(100));
    // While a page is being served the census does not run; it goes on when the page answers.
    let serving = pages.serve();
    let waiter = { let pages = Arc::clone(&pages); std::thread::spawn(move || { pages.wait_idle(Instant::now(), FIRST_PAGE_WAIT); Instant::now() }) };
    std::thread::sleep(Duration::from_millis(150));
    let answered = Instant::now();
    drop(serving);
    assert!(waiter.join().unwrap() >= answered, "the census resumed only after the page answered");
    // After a page answered and none is in flight it does not wait.
    let started = Instant::now();
    pages.wait_idle(Instant::now(), FIRST_PAGE_WAIT);
    assert!(started.elapsed() < Duration::from_millis(100));
    assert_eq!(chunk_for(200), 308);
    assert_eq!(chunk_for(24), 44);
    assert_eq!(chunk_for(1), 32);
    assert!(crate::schema::defined_names().contains(&"idx_sb_library_kind_ext".to_owned()));
    assert!(voxvulgi_kernel::schema::is_additive(KIND_INDEX));
}

#[test]
fn wp0360_request_filters() {
    let t = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
    let req = request(&json!({"view": "pictures", "tag_ids": [t, t], "album_id": t, "query": "  x "})).unwrap();
    assert_eq!((req.filters.tag_ids.len(), req.filters.album_id.as_deref(), req.query.as_deref()), (1, Some(t), Some("x")));
    assert!(request(&json!({"tag_ids": [t, t.replace('0', "1"), t.replace('0', "2"), t.replace('0', "3"), t.replace('0', "4")]})).is_err());
    assert!(request(&json!({"tag_ids": ["not-a-tag"]})).is_err());
    assert!(request(&json!({"album_id": "x"})).is_err());
    let none = request(&json!({"tag_ids": null, "album_id": null})).unwrap();
    assert!(!filtered(&none.filters) && none.view == View::All);
}
