use super::*;

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0393_subscription_overview_and_repair() {
    with_store(|store, paths, root| {
        prepare(store);
        let id = subscription(store, paths, Provider::Youtube, "first");
        subscription(store, paths, Provider::Youtube, "other");
        let before = store
            .desktop_youtube_subscription(paths, &id)
            .unwrap()
            .unwrap();
        let rename = |url: &str, title: &str, confirmed| {
            store.desktop_update_youtube_source(
                paths,
                &id,
                "New name",
                url,
                &before.source_url,
                title,
                confirmed,
            )
        };
        let renamed = rename(&before.source_url, "first", false).unwrap();
        assert_eq!(renamed.title, "New name");
        assert_eq!(renamed.folder_map, before.folder_map);
        assert!(rename(&before.source_url, "first", false).is_err());
        assert!(rename(&provider_url(Provider::Youtube, "other"), "New name", true).is_err());
        assert!(rename(
            "https://www.youtube.com/playlist?list=PLdemo",
            "New name",
            true
        )
        .is_err());
        let changed = provider_url(Provider::Youtube, "corrected");
        assert!(rename(&changed, "New name", true).is_err());
        let next = "https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv/videos".to_string();
        assert!(rename(&next, "New name", true).is_err());
        store
            .query(
                r#"
            CREATE media_source_membership:prior SET service='youtube', media_id='previous001',
                source_subscription_id=$sid RETURN NONE;
            CREATE media_provider_metadata:prior SET service='youtube', media_id='previous001',
                uploader_id='UCabcdefghijklmnopqrstuv' RETURN NONE;
        "#,
                json!({"sid":id}),
            )
            .unwrap();
        assert!(rename(&next.replace("uv/", "wx/"), "New name", true).is_err());
        assert!(rename(&next.replace("/videos", "/shorts"), "New name", true).is_err());
        assert!(rename(&next, "New name", false).is_err());
        let repaired = rename(&next, "New name", true).unwrap();
        assert_eq!(
            (repaired.id.as_str(), repaired.source_url),
            (id.as_str(), next)
        );
        assert_eq!(repaired.folder_map, before.folder_map);
        library_file(
            store,
            "saved",
            "https://www.youtube.com/watch?v=abcdefghijk",
            &root.join("saved.mkv"),
        );
        store.query(r#"
            CREATE media_source_identity:youtube__abcdefghijk SET service='youtube', media_id='abcdefghijk',
              canonical_url='https://www.youtube.com/watch?v=abcdefghijk', library_item_id='saved' RETURN NONE;
            CREATE media_source_membership:one SET service='youtube', media_id='abcdefghijk', source_subscription_id=$sid RETURN NONE;
            CREATE media_source_membership:two SET service='youtube', media_id='noitem00000', source_subscription_id=$sid RETURN NONE;
            CREATE job:pending SET vv_id='pending', type='youtube_subscription_refresh_v1', status='queued',
              track='youtube_recurring', params_json=$params, created_at_ms=1 RETURN NONE;
            CREATE job:active SET vv_id='active', type='download_direct_url', status='running',
              track='youtube_recurring', params_json='{}', created_at_ms=1 RETURN NONE;
            CREATE job:single SET vv_id='single', type='download_direct_url', status='queued',
              track='youtube_single', params_json='{}', created_at_ms=1 RETURN NONE;
        "#,json!({"sid":id,"params":json!({"subscription_id":id}).to_string()})).unwrap();
        let overview = store.desktop_youtube_subscription_overview(true).unwrap();
        assert_eq!(overview["checks_queued"], 1);
        assert_eq!(overview["checks_running"], 0);
        assert_eq!(overview["downloads_queued"], 0);
        assert_eq!(overview["downloads_running"], 1);
        assert_eq!(overview["queued_check_ids"], json!([id]));
        assert_eq!(overview["library_counts"][&id], 1);
        assert_eq!(
            store
                .desktop_library_file_actions(&["saved".into()])
                .unwrap(),
            json!({"available":["saved"],"ids":[]})
        );
        store
            .query(
                "UPDATE library_item:saved SET file_status='operator_deleted' RETURN NONE;",
                json!({}),
            )
            .unwrap();
        assert_eq!(
            store
                .desktop_library_file_actions(&["saved".into()])
                .unwrap(),
            json!({"available":[],"ids":["saved"]})
        );
        assert!(
            store.desktop_youtube_subscription_overview(false).unwrap()["library_counts"].is_null()
        );
    })
}

#[test]
#[ignore = "explicitly creates a fresh paused profile for the hidden gallery debugger"]
fn wp0395_gallery_debug_profile() {
    use crate::surreal_desktop_runtime::{DesktopSurrealRuntime, NativeProfileSeed};
    use std::fs;
    let Some(output) = std::env::var_os("VV_GALLERY_PROOF_DIR") else {
        return;
    };
    let folder = tempfile::Builder::new()
        .prefix("gallery_")
        .tempdir_in(&output)
        .unwrap();
    let profile = folder.path().canonicalize().unwrap();
    fs::create_dir(profile.join("config")).unwrap();
    let paths = AppPaths::new(profile.clone());
    let tool = paths.tools_dir().join("surrealdb/surreal.exe");
    fs::create_dir_all(tool.parent().unwrap()).unwrap();
    fs::copy(pinned_server(), &tool).unwrap();
    let mut runtime = DesktopSurrealRuntime::start_installed_with_migration(
        &profile,
        &tool,
        || NativeProfileSeed::for_paths(&paths),
        |_, _| Err("unexpected migration in an empty profile".into()),
    )
    .unwrap();
    let store = runtime.store();
    let sid = save_subscription(
        store,
        &paths,
        Provider::Youtube,
        None,
        "StudioSessions",
        false,
    );
    let sibling = save_subscription(store, &paths, Provider::Youtube, None, "WeekendLive", false);
    let dir = profile.join("worker_media");
    fs::create_dir(&dir).unwrap();
    store
        .query(
            "UPDATE video_library SET root_path=string::slice($root,1) RETURN NONE;",
            json!({"root":format!("~{}",dir.display())}),
        )
        .unwrap();
    fs::create_dir_all(paths.thumbnail_cache_dir()).unwrap();
    for n in 0..68 {
        let media = format!("tvvideo{n:04}");
        let id = format!("fd000000-0000-4000-8000-{n:012}");
        let url = format!("https://www.youtube.com/watch?v={media}");
        let file = dir.join(format!("saved{n:03}.mkv"));
        fs::write(&file, b"disposable gallery fixture").unwrap();
        library_file(store, &id, &url, &file);
        let poster = Path::new(&output).join(format!("frame{}.jpg", 1 + n % 6));
        if n != 65 && poster.is_file() {
            let cache = crate::library::thumbnail_cache_path(&paths, &id);
            fs::copy(poster, &cache).unwrap();
            store.query("UPDATE type::record('library_item',$id) SET thumbnail_path=string::slice($path,1) RETURN NONE;",
                json!({"id":id,"path":format!("~{}",cache.display())})).unwrap();
        }
        let title = [
            "Live from the studio",
            "Soundcheck and behind the scenes",
            "Winter showcase",
            "On stage in Seoul",
        ][n % 4];
        store.query(r#"
            UPDATE type::record('library_item',$id) SET title=string::slice($title,1), created_at_ms=$time, duration_ms=204000 RETURN NONE;
            CREATE type::record('media_source_identity',string::concat('youtube__',$media)) SET service='youtube',
                media_id=$media, canonical_url=$url, library_item_id=$id, updated_at_ms=$time RETURN NONE;
            CREATE media_source_membership SET service='youtube', media_id=$media, source_subscription_id=$sid RETURN NONE;
            IF $shared { CREATE media_source_membership SET service='youtube', media_id=$media, source_subscription_id=$sibling RETURN NONE; };
        "#,json!({"id":id,"media":media,"url":url,"sid":sid,"sibling":sibling,"shared":n%4==3,
            "title":format!("~{title} · Episode {}",n+1),"time":1710000000000i64+n as i64*86400000})).unwrap();
    }
    let counts = store.desktop_youtube_subscription_overview(true).unwrap();
    assert_eq!(counts["library_counts"][&sid], 68);
    let removed = vec!["fd000000-0000-4000-8000-000000000000".to_owned()];
    let plan = store.desktop_library_delete_plan(&paths, &removed).unwrap();
    assert_eq!(plan.files.len(), 1);
    assert_eq!(
        plan.files[0].path,
        dir.join("saved000.mkv").to_string_lossy()
    );
    let receipt = store
        .desktop_delete_library_files_with_plan(
            &paths,
            &removed,
            "permanent",
            &[],
            Some(&plan.files),
        )
        .unwrap();
    assert_eq!(receipt.deleted, 1, "{:?}", receipt.results);
    assert!(!dir.join("saved000.mkv").exists());
    let covers = store
        .desktop_subscription_thumbnail_projection(&[sid.clone(), sibling.clone()])
        .unwrap();
    assert!(covers
        .iter()
        .all(|(_, item)| item.as_deref() == Some("fd000000-0000-4000-8000-000000000067")));
    let loose = store
        .desktop_library_selection_snapshot_with_paths(
            &crate::library::LibraryQueryOptions {
                loose_videos_only: true,
                ..Default::default()
            },
            Some(&paths),
        )
        .unwrap();
    assert_eq!(loose.filtered_total, 67);
    assert_eq!(
        store.desktop_youtube_subscription_overview(true).unwrap()["library_counts"][&sid],
        67
    );
    runtime.shutdown().unwrap();
    eprintln!("gallery_profile={}", folder.keep().display());
}
