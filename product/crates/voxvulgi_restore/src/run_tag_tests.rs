//! WP-0360: restore of tags, albums and their links (decision restore).

use super::*;
use crate::test_support::{draft, link_draft, source_copy, tag_draft, Fake};
use crate::report::TAG_KINDS;
use voxvulgi_kernel::EntryKind::{NoteText, TagLink, TagName, TagPos, TagState};

const BEST: &str = "11111111-1111-4111-8111-111111111111";
const OLD: &str = "22222222-2222-4222-8222-222222222222";
const NEW: &str = "33333333-3333-4333-8333-333333333333";
const GONE: &str = "44444444-4444-4444-8444-444444444444";
const UNKNOWN: &str = "55555555-5555-4555-8555-555555555555";

fn input(source: &Path) -> RestoreInput {
    RestoreInput { source_dir: source.to_string_lossy().into_owned(), pictures_dir: None, path_prefixes: vec![], allow_partial: false }
}

fn library(fake: &Fake, n: usize) {
    for i in 0..n {
        fake.library_item(&format!("lib-{i}"), "available", i as i64, &format!("m/lib-{i}.jpg"));
    }
}

fn counts(report: &RestoreReport, kind: &str) -> (u64, u64, u64, u64, u64) {
    let k = report.per_kind[kind];
    (k.in_copy, k.restored, k.already, k.kept, k.not_matched)
}

fn tables(fake: &Fake) -> String {
    let t = fake.tables();
    json!({"items": t.sb_item, "notes": t.sb_note, "tags": t.tag, "links": t.links, "library": t.library}).to_string()
}

/// A source with an album (two members in a set order), a tag merged into another, a deleted tag
/// and links: lib-0 linked to NEW, lib-1 linked then unlinked from NEW.
fn source_drafts() -> Vec<voxvulgi_kernel::EntryDraft> {
    vec![
        tag_draft(TagName, BEST, "album", json!("Best")),
        tag_draft(TagState, BEST, "album", json!("active")),
        tag_draft(TagName, NEW, "tag", json!("new gown")),
        tag_draft(TagState, NEW, "tag", json!("active")),
        tag_draft(TagName, OLD, "tag", json!("old gown")),
        tag_draft(TagState, OLD, "tag", json!("active")),
        tag_draft(TagState, OLD, "tag", json!(format!("merged:{NEW}"))),
        tag_draft(TagName, GONE, "tag", json!("gone")),
        tag_draft(TagState, GONE, "tag", json!("active")),
        tag_draft(TagState, GONE, "tag", json!("deleted")),
        link_draft(TagLink, "lib-3", BEST, "album", json!(true)),
        link_draft(TagPos, "lib-3", BEST, "album", json!("a1")),
        link_draft(TagLink, "lib-2", BEST, "album", json!(true)),
        link_draft(TagPos, "lib-2", BEST, "album", json!("a0")),
        link_draft(TagLink, "lib-0", NEW, "tag", json!(true)),
        link_draft(TagLink, "lib-1", NEW, "tag", json!(true)),
        link_draft(TagLink, "lib-1", NEW, "tag", json!(false)),
        draft(NoteText, "lib-0", None, None, json!("note")),
    ]
}

#[test]
fn wp0360_merged_and_deleted_states_restore() {
    let source = source_copy("tags_states", &source_drafts());
    let fake = Fake::default();
    library(&fake, 4);
    let report = run_restore(&fake.env(None), &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!(report.tags_mapped_by["created"], 4);
    assert_eq!(counts(&report, "tag.name"), (4, 4, 0, 0, 0));
    assert_eq!(counts(&report, "tag.state"), (4, 4, 0, 0, 0));
    let t = fake.tables();
    assert_eq!((t.tag[OLD]["sb_state"].clone(), t.tag[OLD]["merged_into"].clone()), (json!("merged"), json!(NEW)));
    assert_eq!(t.tag[GONE]["sb_state"], json!("deleted"));
    assert_eq!((t.tag[BEST]["kind"].clone(), t.tag[BEST]["name"].clone(), t.tag[BEST]["sb_state"].clone()), (json!("album"), json!("Best"), json!("active")));
}

#[test]
fn wp0360_links_fill_rule_and_already() {
    let source = source_copy("tags_links", &source_drafts());
    let fake = Fake::default();
    library(&fake, 5);
    // This profile already holds NEW with another name ("kept"), and a detached link of lib-0.
    fake.tag(NEW, "tag", "Brand new", "active", None);
    fake.link(NEW, "lib-0", false, None);
    let env = fake.env(None);
    let report = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!(report.tags_mapped_by["id"], 1);
    assert_eq!(fake.tables().tag[NEW]["name"], json!("Brand new"), "this profile keeps its name");
    assert_eq!(counts(&report, "tag.name").3, 1);
    // lib-0: a row exists (detached) -> kept; lib-1: not linked and no row -> already;
    // lib-2 and lib-3: written with their keys.
    assert_eq!(counts(&report, "tag.link"), (4, 2, 1, 1, 0));
    assert_eq!(counts(&report, "tag.pos"), (2, 2, 0, 0, 0));
    {
        let t = fake.tables();
        assert_eq!(t.links[&format!("{BEST}.lib-2")]["pos"], json!("a0"));
        assert_eq!(t.links[&format!("{BEST}.lib-3")]["pos"], json!("a1"));
        assert_eq!(t.links[&format!("{NEW}.lib-0")]["linked"], json!(false), "kept, never overwritten");
        assert!(!t.links.contains_key(&format!("{NEW}.lib-1")));
    }
    // A second restore changes nothing.
    let before = tables(&fake);
    let saves = fake.saves().len();
    let again = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!((tables(&fake), fake.saves().len()), (before, saves));
    assert_eq!(again.tags_mapped_by["id"], 4);
    assert_eq!(counts(&again, "tag.link").1, 0);
}

#[test]
fn wp0360_link_of_unknown_tag_counted() {
    let drafts = vec![
        link_draft(TagLink, "lib-0", UNKNOWN, "tag", json!(true)),
        link_draft(TagLink, "lib-0", NEW, "tag", json!(true)),
        tag_draft(TagName, NEW, "tag", json!("new gown")),
        link_draft(TagLink, "gone-item", NEW, "tag", json!(true)),
    ];
    let source = source_copy("tags_unknown", &drafts);
    let fake = Fake::default();
    library(&fake, 1);
    let report = run_restore(&fake.env(None), &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!(report.links_tag_not_found, 1);
    assert_eq!(counts(&report, "tag.link"), (3, 1, 0, 0, 1), "the unmatched item's link is not matched");
    assert!(fake.tables().links.contains_key(&format!("{NEW}.lib-0")));
}

#[test]
fn wp0360_definitions_before_links() {
    let source = source_copy("tags_order", &source_drafts());
    let fake = Fake::default();
    library(&fake, 4);
    run_restore(&fake.env(None), &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    let kinds: Vec<&str> = fake.saves().iter().flat_map(|s| s.kinds.clone()).collect();
    let last_def = kinds.iter().rposition(|k| k.starts_with("tag.name") || k.starts_with("tag.state")).unwrap();
    let first_link = kinds.iter().position(|k| *k == "tag.link" || *k == "tag.pos").unwrap();
    assert!(last_def < first_link, "{kinds:?}");
    assert!(fake.saves().iter().all(|s| s.actor == "restore" && s.lines <= 200));
}

#[test]
fn wp0360_preview_writes_nothing_with_tags() {
    let source = source_copy("tags_preview", &source_drafts());
    let fake = Fake::default();
    library(&fake, 4);
    let env = fake.env(None);
    let before = tables(&fake);
    let preview = run_restore(&env, &input(&source), true, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!(tables(&fake), before, "a preview writes nothing");
    assert!(fake.saves().is_empty());
    let run = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
    assert_eq!(run.per_kind, preview.per_kind, "the preview counts what the run does");
    assert_eq!(run.tags_mapped_by, preview.tags_mapped_by);
    for kind in TAG_KINDS {
        assert!(preview.per_kind.contains_key(kind), "{kind}");
    }
}
