use super::*;
use rusqlite::params;

#[test]
fn borrowed_contains_matches_literal_folded_instr_for_unicode_nul_and_empty_values() {
    let conn = database();
    for text in [
        None,
        Some(""),
        Some("ÉCOLE 영상"),
        Some("İSTANBUL Σσς K"),
        Some("emoji🦀e\u{301} %_"),
        Some("before\0AFTER"),
    ] {
        for needle in [
            "", "école", "영상", "i\u{307}", "σ", "ς", "k", "🦀", "e\u{301}", "%_", "\0after",
            "after", "absent",
        ] {
            let actual: (bool, bool) = conn
                .query_row(
                    "SELECT vv_library_contains(?1,?2),instr(vv_library_fold(?1),?2)>0",
                    params![text, needle],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(actual.0, actual.1, "text={text:?}; needle={needle:?}");
        }
    }
}

#[test]
fn optimized_query_matches_reference_across_full_option_matrix() {
    let conn = database();
    for index in 0..12 {
        seed(
            &conn,
            &format!("item-{index}"),
            index,
            "Imported ÉCOLE 영상",
        );
    }
    conn.execute_batch("UPDATE library_item SET file_status='operator_deleted' WHERE id='item-1';
        UPDATE library_item SET file_status='delete_pending' WHERE id='item-2';
        UPDATE library_item SET media_path='sound.aac',width=NULL,height=NULL,video_codec='' WHERE id='item-3';
        UPDATE library_item SET media_path='photo.avif',width=NULL,height=NULL,video_codec='',audio_codec='' WHERE id='item-4';
        INSERT INTO media_source_identity VALUES('youtube','yt-shared','https://youtu.be/shared','item-0'),('instagram','ig-shared','https://instagram.com/p/shared','item-0'),('tiktok','tt-other','https://tiktok.com/@fixture/video/other','item-5');
        INSERT INTO library_download_lineage VALUES('item-0','instagram','single','instagram_single',999),('item-5','tiktok','subscription','tiktok_recurring',1000);
        INSERT INTO media_provider_metadata VALUES('youtube','yt-shared','Remote Youtube','uploader-y','Uploader Y',NULL,NULL),('instagram','ig-shared','Remote Instagram','uploader-i','Uploader I',NULL,NULL);
        INSERT INTO media_title_override VALUES('instagram','ig-shared','Operator preferred');
        INSERT INTO media_source_membership VALUES('youtube','yt-shared','source-a','Shared playlist','https://source/one'),('instagram','ig-shared','source-b','Other shared playlist','https://source/two');
        INSERT INTO tag VALUES('tag','literal%_tag'); INSERT INTO library_item_tag VALUES('item-7','tag');
        INSERT INTO smart_tag VALUES('smart','topic','Smart 영상'); INSERT INTO library_item_smart_tag VALUES('item-8','smart',1);").unwrap();
    let mut filters = vec![LibraryQueryOptions::default()];
    for status in ["all", "operator_deleted"] {
        filters.push(LibraryQueryOptions {
            file_status: Some(status.into()),
            ..Default::default()
        });
    }
    for source in ["local", "youtube", "instagram", "tiktok"] {
        filters.push(LibraryQueryOptions {
            source: Some(source.into()),
            ..Default::default()
        });
    }
    for kind in ["audio", "image", "video", "other", "favorites"] {
        filters.push(LibraryQueryOptions {
            media_type: Some(kind.into()),
            favorite_item_ids: Some(vec!["item-0".into(), "item-7".into()]),
            ..Default::default()
        });
    }
    filters.push(LibraryQueryOptions {
        favorite_item_ids: Some(Vec::new()),
        ..Default::default()
    });
    filters.push(LibraryQueryOptions {
        source_subscription_id: Some("source-a".into()),
        ..Default::default()
    });
    filters.push(LibraryQueryOptions {
        single_video_only: true,
        lineage_work_track: Some("instagram_single".into()),
        lineage_created_at_sort: true,
        ..Default::default()
    });
    for base in filters {
        for needle in [
            "",
            "école 영상",
            "Operator preferred",
            "Uploader Y",
            "Shared playlist",
            "literal%_tag",
            "Smart 영상",
        ] {
            for sort in ["date", "title"] {
                for direction in ["asc", "desc"] {
                    let options = LibraryQueryOptions {
                        query: Some(needle.into()),
                        sort_by: Some(sort.into()),
                        direction: Some(direction.into()),
                        ..base.clone()
                    };
                    let predicate = Predicate::new(&options).unwrap();
                    let sql = format!(
                        "{} SELECT id,canonical_service FROM matching ORDER BY {}",
                        include_str!("test_data/query_reference.sql"),
                        predicate.order
                    );
                    let mut reference = conn.prepare(&sql).unwrap();
                    let reference_args = predicate.values().into_iter().take(reference.parameter_count());
                    let expected = reference
                        .query_map(rusqlite::params_from_iter(reference_args), |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                        })
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap();
                    assert_eq!(
                        query_ids_snapshot(&conn, &options).unwrap().item_ids,
                        expected.iter().map(|row| row.0.clone()).collect::<Vec<_>>(),
                        "{options:?}"
                    );
                    for offset in [0, 4, 999] {
                        let actual = query_page(&conn, 3, offset, &options).unwrap();
                        assert_eq!(actual.filtered_total, expected.len(), "{options:?}");
                        assert_eq!(
                            actual
                                .hits
                                .into_iter()
                                .map(|row| (row.id, row.canonical_service))
                                .collect::<Vec<_>>(),
                            expected
                                .iter()
                                .skip(offset)
                                .take(3)
                                .cloned()
                                .collect::<Vec<_>>(),
                            "{options:?}; offset={offset}"
                        );
                    }
                }
            }
        }
    }
}

pub(super) fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE library_item(id TEXT PRIMARY KEY,created_at_ms INTEGER,title TEXT,media_path TEXT,source_uri TEXT,video_codec TEXT,audio_codec TEXT,file_status TEXT,width INTEGER,height INTEGER,source_type TEXT);
        CREATE TABLE library_download_lineage(item_id TEXT PRIMARY KEY,service TEXT,origin_kind TEXT,work_track TEXT,item_created_at_ms INTEGER);
        CREATE TABLE media_source_identity(service TEXT,media_id TEXT,canonical_url TEXT,library_item_id TEXT,PRIMARY KEY(service,media_id));
        CREATE INDEX identity_item ON media_source_identity(library_item_id);
        CREATE TABLE media_title_override(service TEXT,media_id TEXT,title TEXT,PRIMARY KEY(service,media_id));
        CREATE TABLE media_provider_metadata(service TEXT,media_id TEXT,raw_title TEXT,uploader_id TEXT,uploader_name TEXT,canonical_url TEXT,source_url TEXT,PRIMARY KEY(service,media_id));
        CREATE TABLE media_source_membership(service TEXT,media_id TEXT,source_subscription_id TEXT,source_title_snapshot TEXT,source_url_snapshot TEXT);
        CREATE TABLE tag(id TEXT PRIMARY KEY,name TEXT);
        CREATE TABLE library_item_tag(item_id TEXT,tag_id TEXT,PRIMARY KEY(item_id,tag_id));
        CREATE TABLE smart_tag(id TEXT PRIMARY KEY,kind TEXT,value TEXT);
        CREATE TABLE library_item_smart_tag(item_id TEXT,smart_tag_id TEXT,confidence REAL,PRIMARY KEY(item_id,smart_tag_id));").unwrap();
    configure_connection(&conn, |_, _, override_title, remote_title, imported| {
        override_title
            .or(remote_title)
            .or(imported)
            .unwrap_or_default()
    })
    .unwrap();
    conn
}

pub(super) fn seed(conn: &Connection, id: &str, created: i64, title: &str) {
    conn.execute("INSERT INTO library_item VALUES(?1,?2,?3,?4,'file://source','h264','aac','available',1920,1080,'local_file')",
        params![id, created, title, format!("/fixture/{id}.mkv")]).unwrap();
}

#[test]
fn canonical_matching_precedes_pagination_and_snapshot_has_every_id() {
    let conn = database();
    for index in 0..253 {
        seed(&conn, &format!("item-{index:03}"), index, "ÉCOLE 영상");
    }
    let tx = conn.unchecked_transaction().unwrap();
    let options = LibraryQueryOptions {
        query: Some("école 영상".into()),
        ..Default::default()
    };
    let first = query_page(&tx, 200, 0, &options).unwrap();
    let second = query_page(&tx, 200, 200, &options).unwrap();
    assert_eq!(first.filtered_total, 253);
    assert_eq!(first.hits.len(), 200);
    assert_eq!(second.filtered_total, 253);
    assert_eq!(second.hits.len(), 53);
    let snapshot = query_ids_snapshot(&tx, &options).unwrap();
    assert_eq!(snapshot.filtered_total, 253);
    assert_eq!(
        snapshot.item_ids,
        first
            .hits
            .iter()
            .chain(&second.hits)
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        snapshot
            .item_ids
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        253
    );
}

#[test]
fn favorites_are_a_full_canonical_predicate_including_the_empty_set() {
    let conn = database();
    for index in 0..205 {
        seed(&conn, &format!("item-{index:03}"), index, "video");
    }
    let mut options = LibraryQueryOptions {
        media_type: Some("favorites".into()),
        favorite_item_ids: Some(vec!["item-000".into()]),
        ..Default::default()
    };
    let page = query_page(&conn, 200, 0, &options).unwrap();
    assert_eq!(page.filtered_total, 1);
    assert_eq!(page.hits[0].id, "item-000");
    options.favorite_item_ids = Some(Vec::new());
    assert_eq!(
        query_page(&conn, 200, 0, &options).unwrap().filtered_total,
        0
    );
    options.favorite_item_ids = None;
    assert_eq!(
        query_page(&conn, 200, 0, &options).unwrap().filtered_total,
        0
    );
}

#[test]
fn added_date_and_cached_availability_filter_the_same_complete_set_as_selection() {
    let conn = database();
    for (id, date, title) in [
        ("before", 1, "도리"),
        ("included-start", 2, "도리"),
        ("included-later", 3, "도리"),
        ("unrelated", 3, "Other title"),
        ("missing", 4, "도리"),
        ("until", 5, "도리"),
    ] {
        seed(&conn, id, date, title);
    }
    conn.execute_batch("CREATE TABLE media_availability_observation(path TEXT PRIMARY KEY,state TEXT,observed_at_ms INTEGER,next_refresh_at_ms INTEGER,invalidated_at_ms INTEGER);
        INSERT INTO media_availability_observation VALUES
        ('/fixture/before.mkv','present',1,2,NULL),
        ('/fixture/included-start.mkv','present',1,2,NULL),
        ('/fixture/included-later.mkv','present',1,2,NULL),
        ('/fixture/unrelated.mkv','present',1,2,NULL),
        ('/fixture/missing.mkv','missing',1,2,NULL),
        ('/fixture/until.mkv','present',1,2,NULL);").unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for source in ["all", "local"] {
        let options = LibraryQueryOptions {
            query: Some("도리".into()),
            source: Some(source.into()),
            date_from_ms: Some(2),
            date_until_ms: Some(5),
            availability: Some("present".into()),
            ..Default::default()
        };
        let selection = query_ids_snapshot(&tx, &options).unwrap();
        assert_eq!(selection.filtered_total, 2);
        assert_eq!(selection.item_ids, ["included-later", "included-start"]);
        for (offset, expected) in [Some("included-later"), Some("included-start"), None]
            .into_iter()
            .enumerate()
        {
            let page = query_page(&tx, 1, offset, &options).unwrap();
            assert_eq!(page.filtered_total, 2);
            assert_eq!(page.hits.first().map(|item| item.id.as_str()), expected);
        }
    }
}

#[test]
fn unknown_availability_includes_unobserved_and_invalidated_paths() {
    let conn = database();
    for (id, date) in [
        ("absent", 1),
        ("invalidated", 2),
        ("missing", 3),
        ("unreachable", 4),
        ("slow", 5),
        ("present", 6),
    ] {
        seed(&conn, id, date, "Video");
    }
    conn.execute_batch("CREATE TABLE media_availability_observation(path TEXT PRIMARY KEY,state TEXT,invalidated_at_ms INTEGER);
        INSERT INTO media_availability_observation VALUES
        ('/fixture/invalidated.mkv','present',42),
        ('/fixture/missing.mkv','missing',NULL),
        ('/fixture/unreachable.mkv','unreachable',NULL),
        ('/fixture/slow.mkv','slow',NULL),
        ('/fixture/present.mkv','present',NULL);").unwrap();
    for (availability, expected) in [
        ("unknown", vec!["invalidated", "absent"]),
        ("missing", vec!["missing"]),
        ("unreachable", vec!["unreachable"]),
        ("slow", vec!["slow"]),
        ("present", vec!["present"]),
    ] {
        let options = LibraryQueryOptions {
            availability: Some(availability.into()),
            ..Default::default()
        };
        let page = query_page(&conn, 10, 0, &options).unwrap();
        assert_eq!(page.filtered_total, expected.len());
        assert_eq!(
            page.hits.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            query_ids_snapshot(&conn, &options).unwrap().item_ids,
            expected
        );
    }
}

#[test]
fn all_identity_metadata_and_memberships_are_searchable_without_duplicate_rows() {
    let conn = database();
    seed(&conn, "shared", 1, "Filename");
    conn.execute_batch("INSERT INTO media_source_identity VALUES('youtube','first-provider-id','https://youtu.be/first','shared');
        INSERT INTO media_source_identity VALUES('instagram','second-provider-id','https://instagram.com/p/second','shared');
        INSERT INTO media_provider_metadata VALUES('youtube','first-provider-id','Remote title','channel-id','Élodie Channel','https://youtube.com/first','https://youtube.com/original');
        INSERT INTO media_title_override VALUES('youtube','first-provider-id','Operator title');
        INSERT INTO media_source_membership VALUES('youtube','first-provider-id','playlist-1','Playlist phrase','https://youtube.com/playlist?list=1');
        INSERT INTO media_source_membership VALUES('instagram','second-provider-id','playlist-2','Second source','https://instagram.com/profile');").unwrap();
    for query in [
        "remote title",
        "operator title",
        "élodie",
        "channel-id",
        "second-provider-id",
        "playlist phrase",
        "youtube.com/original",
    ] {
        let options = LibraryQueryOptions {
            query: Some(query.into()),
            ..Default::default()
        };
        let page = query_page(&conn, 200, 0, &options).unwrap();
        assert_eq!(page.filtered_total, 1, "{query}");
        assert_eq!(page.hits[0].id, "shared");
        assert_eq!(page.hits[0].canonical_service.as_deref(), Some("youtube"));
    }
    let options = LibraryQueryOptions {
        source_subscription_id: Some("playlist-2".into()),
        ..Default::default()
    };
    assert_eq!(
        query_ids_snapshot(&conn, &options).unwrap().item_ids,
        vec!["shared"]
    );
}

#[test]
fn lineage_controls_service_and_display_title_order() {
    let conn = database();
    seed(&conn, "shared", 1, "A filename");
    seed(&conn, "local", 2, "Middle title");
    conn.execute_batch("INSERT INTO media_source_identity VALUES('youtube','yt','https://youtu.be/yt','shared');
        INSERT INTO media_source_identity VALUES('instagram','ig','https://instagram.com/p/ig','shared');
        INSERT INTO library_download_lineage(item_id,service,origin_kind) VALUES('shared','instagram','single');
        INSERT INTO media_provider_metadata VALUES('youtube','yt','A YouTube title',NULL,NULL,NULL,NULL);
        INSERT INTO media_provider_metadata VALUES('instagram','ig','Z Instagram title',NULL,NULL,NULL,NULL);").unwrap();
    let options = LibraryQueryOptions {
        sort_by: Some("title".into()),
        direction: Some("asc".into()),
        ..Default::default()
    };
    let page = query_page(&conn, 200, 0, &options).unwrap();
    assert_eq!(
        page.hits
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["local", "shared"]
    );
    assert_eq!(page.hits[1].canonical_service.as_deref(), Some("instagram"));
    let local = LibraryQueryOptions {
        source: Some("local".into()),
        ..Default::default()
    };
    assert_eq!(
        query_ids_snapshot(&conn, &local).unwrap().item_ids,
        vec!["local"]
    );
}

#[test]
fn lifecycle_and_literal_metacharacters_do_not_change_search_scope() {
    let conn = database();
    seed(&conn, "literal", 1, "100%_literal");
    seed(&conn, "decoy", 2, "100xxliteral");
    conn.execute(
        "UPDATE library_item SET file_status='operator_deleted' WHERE id='literal'",
        [],
    )
    .unwrap();
    let options = LibraryQueryOptions {
        query: Some("%_".into()),
        file_status: Some("all".into()),
        ..Default::default()
    };
    assert_eq!(
        query_ids_snapshot(&conn, &options).unwrap().item_ids,
        vec!["literal"]
    );
    let available = LibraryQueryOptions {
        file_status: Some("available".into()),
        ..options
    };
    assert!(query_ids_snapshot(&conn, &available)
        .unwrap()
        .item_ids
        .is_empty());
}

#[test]
fn persisted_tags_and_smart_tag_values_are_searchable_before_pagination() {
    let conn = database();
    seed(&conn, "tagged", 1, "An ordinary filename");
    conn.execute_batch(
        "INSERT INTO tag VALUES('tag-one','ÉLODIE favorites');
        INSERT INTO library_item_tag VALUES('tagged','tag-one');
        INSERT INTO smart_tag VALUES('smart-one','person','Performer needle');
        INSERT INTO library_item_smart_tag VALUES('tagged','smart-one',0.9);",
    )
    .unwrap();
    for query in ["élodie favorites", "performer needle"] {
        let options = LibraryQueryOptions {
            query: Some(query.into()),
            ..Default::default()
        };
        let page = query_page(&conn, 200, 0, &options).unwrap();
        assert_eq!(page.filtered_total, 1, "{query}");
        assert_eq!(page.hits[0].id, "tagged");
    }
}

#[test]
fn every_image_crawler_extension_matches_the_image_filter() {
    let conn = database();
    let extensions = [
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "svg", "avif", "heic",
    ];
    for extension in extensions {
        seed(&conn, extension, 1, "Image item");
        conn.execute("UPDATE library_item SET media_path=?1,width=NULL,height=NULL,video_codec=NULL,audio_codec=NULL WHERE id=?2", params![format!("/fixture/image.{extension}"), extension]).unwrap();
    }
    let options = LibraryQueryOptions {
        media_type: Some("image".into()),
        ..Default::default()
    };
    let page = query_page(&conn, 200, 0, &options).unwrap();
    assert_eq!(page.filtered_total, extensions.len());
}
