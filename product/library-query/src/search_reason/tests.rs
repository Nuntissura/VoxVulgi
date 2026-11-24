use super::*;
use crate::{
    query_ids_snapshot,
    sqlite::tests::{database, seed},
    LibraryQueryOptions,
};

#[test]
fn explains_canonical_matches_for_requested_items_only() {
    let conn = database();
    seed(&conn, "requested", 1, "ÉCOLE 도리");
    seed(&conn, "off-page", 2, "ÉCOLE 도리");
    conn.execute_batch("
        UPDATE library_item SET media_path='/archive/file-needle.mkv', source_uri='local-uri'
        WHERE id='requested';
        INSERT INTO media_source_identity VALUES
          ('youtube','identity-needle','https://identity-url','requested'),
          ('instagram','shared-identity','https://other-identity-url','requested');
        INSERT INTO media_title_override VALUES('instagram','shared-identity','manual-heading');
        INSERT INTO media_provider_metadata VALUES
          ('youtube','identity-needle','remote-heading','channel-key','channel-heading','https://canonical-url','https://input-url');
        INSERT INTO media_source_membership VALUES
          ('youtube','identity-needle','playlist-a','playlist-heading','https://playlist-url');
        INSERT INTO tag VALUES('t','literal%_needle');
        INSERT INTO library_item_tag VALUES('requested','t');
        INSERT INTO smart_tag VALUES('st','smart-kind','smart-value');
        INSERT INTO library_item_smart_tag VALUES('requested','st',1);
    ").unwrap();
    let requested = ["requested".to_string()];
    for (query, expected) in [
        ("  éCoLe 도리 ", Title),
        ("file-needle", FilePath),
        ("local-uri", SourceUrl),
        ("h264", Codec),
        ("aac", Codec),
        ("identity-needle", ProviderId),
        ("identity-url", SourceUrl),
        ("manual-heading", TitleOverride),
        ("remote-heading", RemoteTitle),
        ("channel-key", Uploader),
        ("channel-heading", Uploader),
        ("canonical-url", SourceUrl),
        ("input-url", SourceUrl),
        ("playlist-heading", SourceTitle),
        ("playlist-url", SourceUrl),
        ("%_", Tag),
        ("smart-kind", Tag),
        ("smart-value", Tag),
    ] {
        let options = LibraryQueryOptions { query: Some(query.into()), ..Default::default() };
        let snapshot = query_ids_snapshot(&conn, &options).unwrap();
        assert!(snapshot.item_ids.contains(&requested[0]), "{query:?}");
        let reasons = query_match_reasons(&conn, &requested, query).unwrap();
        assert_eq!(reasons, HashMap::from([(requested[0].clone(), expected)]), "{query:?}");
    }
    assert_eq!(query_match_reasons(&conn, &requested, "heading").unwrap()[&requested[0]], TitleOverride);
    for query in ["not a match", "   "] {
        assert!(query_match_reasons(&conn, &requested, query).unwrap().is_empty());
    }
}

#[test]
fn explains_a_synthesized_display_title_only_for_a_blank_import() {
    let conn = database();
    crate::configure_connection(&conn, |_, _, _, _, _| "synthetic heading".into()).unwrap();
    seed(&conn, "blank", 1, " ");
    seed(&conn, "nonblank", 2, "Stored title");
    conn.execute_batch("
        INSERT INTO media_source_identity VALUES
          ('youtube','alpha','https://a','blank'), ('youtube','beta','https://b','nonblank');
    ").unwrap();
    let query = "synthetic heading";
    let options = LibraryQueryOptions { query: Some(query.into()), ..Default::default() };
    let snapshot = query_ids_snapshot(&conn, &options).unwrap();
    assert_eq!(snapshot.item_ids, ["blank"]);
    let reasons = query_match_reasons(&conn, &["blank".into(), "nonblank".into()], query).unwrap();
    assert_eq!(reasons, HashMap::from([("blank".into(), Title)]));
}
