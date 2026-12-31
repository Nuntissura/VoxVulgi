//! WP-0354 K11: file work of the installed layout on a real storage root.
//!
//! Runs only when `VOXVULGI_NAS_TEST_ROOT` names an existing folder called
//! `voxvulgi_wp0354_test`, or a folder inside the local temporary folder for the self-check:
//!
//! `VOXVULGI_NAS_TEST_ROOT=<folder> cargo test --lib surreal_nas_live_root_tests -- --ignored --nocapture`
//!
//! The test works in one new subfolder of that root. It deletes only files and empty folders it
//! created itself, by their exact paths, and never follows a link. Nothing is downloaded: every
//! file is written by the test, and no network name is contacted. The profile and the database are
//! temporary and local.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::surreal_retry_rules_store_tests::{claim_next_single, prepare_store, with_store};
use crate::surreal_trial::SurrealTrial;

const ROOT_NAME: &str = "voxvulgi_wp0354_test";

fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// The root the test may use, or why it may not.
fn accepted_root(raw: &Path) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(raw).map_err(|error| format!("the test root does not answer: {error}"))?;
    if !raw.is_absolute() || !metadata.is_dir() || is_link(&metadata) {
        return Err("the test root must be an absolute, ordinary folder".into());
    }
    if raw.components().any(|part| matches!(part, std::path::Component::ParentDir | std::path::Component::CurDir)) {
        return Err("the test root must not contain . or ..".into());
    }
    let temporary = fs::canonicalize(std::env::temp_dir()).ok()
        .zip(fs::canonicalize(raw).ok())
        .is_some_and(|(temporary, root)| root != temporary && root.starts_with(temporary));
    if temporary || raw.file_name().is_some_and(|name| name == ROOT_NAME) {
        Ok(raw.to_path_buf())
    } else {
        Err(format!("the last folder of the test root must be {ROOT_NAME}"))
    }
}

/// What the test created, removed again by exact path in reverse order.
struct Created {
    run: PathBuf,
    files: RefCell<Vec<PathBuf>>,
    folders: RefCell<Vec<PathBuf>>,
}

impl Created {
    fn new(root: &Path) -> Self {
        let run = root.join(format!("run_{}", Uuid::new_v4().simple()));
        fs::create_dir(&run).expect("create the run folder");
        let created = Self { run: run.clone(), files: RefCell::default(), folders: RefCell::default() };
        created.folders.borrow_mut().push(run);
        created
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.run.join(name);
        fs::create_dir(&folder).expect("create a folder of this run");
        self.folders.borrow_mut().push(folder.clone());
        folder
    }

    /// A folder the product created for this run.
    fn adopt_folder(&self, folder: &Path) {
        assert!(folder.starts_with(&self.run), "{} is outside this run", folder.display());
        let mut missing = Vec::new();
        for parent in folder.ancestors().take_while(|parent| *parent != self.run) {
            if !self.folders.borrow().iter().any(|known| known == parent) { missing.push(parent.to_path_buf()); }
        }
        self.folders.borrow_mut().extend(missing.into_iter().rev());
    }

    fn file(&self, folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(name);
        fs::OpenOptions::new().write(true).create_new(true).open(&path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, b"VoxVulgi WP-0354 test file"))
            .expect("write a file of this run");
        self.files.borrow_mut().push(path.clone());
        path
    }
}

impl Drop for Created {
    fn drop(&mut self) {
        for file in self.files.borrow().iter().rev() {
            if fs::symlink_metadata(file).is_ok_and(|metadata| metadata.is_file() && !is_link(&metadata)) {
                let _ = fs::remove_file(file);
            }
        }
        for folder in self.folders.borrow().iter().rev() {
            // Not recursive: a folder that holds anything else stays.
            if fs::symlink_metadata(folder).is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata)) {
                let _ = fs::remove_dir(folder);
            }
        }
        if self.run.exists() {
            eprintln!("Left in place because it is not empty: {}", self.run.display());
        }
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn item(store: &SurrealTrial, id: &str) -> Value {
    store.query("SELECT * FROM ONLY type::record('library_item',$id);", json!({"id":id})).unwrap().remove(0)
}

/// A saved YouTube video whose file is `path`.
fn library_video(store: &SurrealTrial, id: &str, media: &str, path: &Path) {
    let url = format!("https://www.youtube.com/watch?v={media}");
    store.query(
        "CREATE type::record('library_item',$id) SET vv_id=$id, title=$id, source_type='url_direct', source_uri=$url,
            media_path=string::slice($path,1), duration_ms=1000, width=16, height=16, container='mkv', video_codec='h264',
            audio_codec='aac', thumbnail_path=NULL, file_status='available', created_at_ms=1 RETURN NONE;
         CREATE type::record('media_source_identity',string::concat('youtube__',$media)) SET service='youtube', media_id=$media,
            canonical_url=$url, library_item_id=$id, updated_at_ms=1 RETURN NONE;",
        json!({"id":id,"media":media,"url":url,"path":format!("~{}", text(path))}),
    ).unwrap();
}

#[test]
fn k11_only_the_named_test_root_or_a_local_temporary_folder_is_accepted() {
    let temp = tempfile::tempdir().unwrap();
    assert!(accepted_root(temp.path()).is_ok(), "the self-check runs in the local temporary folder");
    assert!(accepted_root(&std::env::temp_dir()).is_err(), "never the temporary folder itself");
    assert!(accepted_root(Path::new("voxvulgi_wp0354_test")).is_err());
    assert!(accepted_root(&temp.path().join("missing")).is_err());
    assert!(accepted_root(Path::new(env!("CARGO_MANIFEST_DIR"))).is_err(), "any other folder is refused");
    let file = temp.path().join("file");
    fs::write(&file, "x").unwrap();
    assert!(accepted_root(&file).is_err());
}

#[test]
#[ignore = "requires the pinned SurrealDB test server"]
fn installed_social_singles_resolve_separate_archive_roots() {
    use crate::config::{save_feature_storage_roots_config, FeatureStorageRootsConfig};
    use crate::surreal_trial_workers::installed_output_for_test;

    with_store(|store, paths, root| {
        prepare_store(store);
        let shared = root.join("shared");
        let tiktok = root.join("tiktok_archive");
        let instagram = root.join("instagram_archive");
        let explicit = root.join("explicit_destination");
        let youtube = root.join("youtube_archive");
        fs::write(paths.config_dir().join("host_download_dir.txt"), text(&root.join("host_downloads"))).unwrap();
        store.query("UPDATE video_library SET root_path=string::slice($root,1) RETURN NONE;",
            json!({"root":format!("~{}", text(&youtube))})).unwrap();
        paths.set_download_dir_override(&shared).unwrap();
        let work = |service: &str, url: &str| {
            store.enqueue_desktop_provider_urls(vec![url.to_owned()], service, false).unwrap();
            claim_next_single(store, paths, &format!("{service}_single")).unwrap()
        };
        let tiktok_work = work("tiktok", "https://www.tiktok.com/@someone/video/7400000000000000001");
        let instagram_work = work("instagram", "https://www.instagram.com/p/ABCDEFGHIJK/?vv_asset=1");
        for (service, work) in [("tiktok", &tiktok_work), ("instagram", &instagram_work)] {
            let output = installed_output_for_test(store, paths, work).unwrap();
            assert_eq!(output.parent(), Some(shared.join(service).as_path()));
        }

        let youtube_settings = crate::jobs::SurrealInstalledSingleSettings::resolve(paths, None, None).unwrap();
        store.enqueue_installed_video_urls(
            vec!["https://www.youtube.com/watch?v=k11video001".into()], &youtube_settings, &Default::default(),
        ).unwrap();
        let video_work = claim_next_single(store, paths, "youtube_single").unwrap();
        let video_before = installed_output_for_test(store, paths, &video_work).unwrap();
        assert!(video_before.starts_with(&youtube));
        save_feature_storage_roots_config(paths, &FeatureStorageRootsConfig {
            tiktok_root: Some(text(&tiktok)),
            instagram_root: Some(text(&instagram)),
            ..Default::default()
        }).unwrap();

        for (mut work, configured) in [(tiktok_work, tiktok), (instagram_work, instagram)] {
            let output = installed_output_for_test(store, paths, &work).unwrap();
            assert_eq!(output.parent(), Some(configured.as_path()));
            work.params["output_dir"] = json!(text(&explicit));
            assert_eq!(installed_output_for_test(store, paths, &work).unwrap(), explicit);
        }
        assert_eq!(installed_output_for_test(store, paths, &video_work).unwrap(), video_before);
        assert_eq!(paths.effective_download_dir().unwrap(), shared);
    });
}

#[test]
#[ignore = "runs only with VOXVULGI_NAS_TEST_ROOT"]
fn k11_installed_file_work_on_the_test_root() {
    let Some(root) = std::env::var_os("VOXVULGI_NAS_TEST_ROOT").map(PathBuf::from) else {
        eprintln!("VOXVULGI_NAS_TEST_ROOT is not set; nothing was run");
        return;
    };
    let root = accepted_root(&root).unwrap();
    let network = crate::surreal_desktop_library::on_network_storage(&root);
    eprintln!("K11 root {} (network storage: {network})", root.display());
    with_store(|store, paths, _| {
        prepare_store(store);
        let created = Created::new(&root);
        let library = created.folder("library");
        store.query("UPDATE video_library SET root_path=string::slice($root,1) RETURN NONE;",
            json!({"root":format!("~{}", text(&library))})).unwrap();

        // 1. Routing: a download without a saved folder goes to the active library, one with a
        //    saved folder to that folder.
        store.enqueue_worker_urls(vec!["https://media.example/one.mp4".into()]).unwrap();
        let work = claim_next_single(store, paths, "other_video").expect("the direct download is claimed");
        let output = crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap();
        assert!(output.starts_with(&library), "{} is not below the library root", output.display());
        created.adopt_folder(&output);
        store.cancel_trial_work(&work.id).unwrap();
        let saved = created.folder("saved_folder");
        let settings = crate::jobs::SurrealInstalledSingleSettings::resolve(paths, Some(text(&saved)), None).unwrap();
        store.enqueue_installed_video_urls(
            vec!["https://www.youtube.com/watch?v=k11video001".into()], &settings, &Default::default()).unwrap();
        let work = claim_next_single(store, paths, "youtube_single").expect("the saved download is claimed");
        assert_eq!(crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap(), saved);
        store.cancel_trial_work(&work.id).unwrap();
        eprintln!("K11 routing ok");

        // 2. Permanent delete removes exactly the selected file.
        let first = created.file(&library, "first.mkv");
        let neighbour = created.file(&library, "neighbour.mkv");
        library_video(store, "k11first", "k11video002", &first);
        library_video(store, "k11neighbour", "k11video003", &neighbour);
        let receipt = store.desktop_delete_library_files(paths, &["k11first".into()], "permanent", &["k11first".into()]).unwrap();
        assert_eq!((receipt.deleted, receipt.failed), (1, 0), "{:?}", receipt.results);
        assert!(!first.exists() && neighbour.is_file());
        assert_eq!(item(store, "k11first")["file_status"], "operator_deleted");
        eprintln!("K11 permanent delete ok");

        // 3. On network storage a Recycle Bin request deletes nothing unless it was confirmed, and
        //    then deletes exactly that file there. On a local folder it is not exercised here: it
        //    would put the test's file into the user's Recycle Bin.
        let plan = store.desktop_library_delete_plan(paths, &["k11neighbour".into()]).unwrap();
        assert_eq!((plan.network.len(), plan.local), if network { (1, 0) } else { (0, 1) }, "{plan:?}");
        if network {
            let third = created.file(&library, "third.mkv");
            let receipt = store.desktop_delete_library_files(paths, &["k11neighbour".into()], "trash", &[]).unwrap();
            assert_eq!((receipt.deleted, receipt.results[0].outcome.as_str()), (0, "network_delete_not_confirmed"), "{:?}", receipt.results);
            assert!(neighbour.is_file());
            assert_eq!(item(store, "k11neighbour")["file_status"], "available");
            let receipt = store.desktop_delete_library_files(paths, &["k11neighbour".into()], "trash", &["k11neighbour".into()]).unwrap();
            assert_eq!((receipt.deleted, receipt.failed), (1, 0), "{:?}", receipt.results);
            assert!(!neighbour.exists() && third.is_file());
            let row = item(store, "k11neighbour");
            assert_eq!((row["file_status"].as_str(), row["file_delete_method"].as_str()), (Some("operator_deleted"), Some("permanent")));
            assert_ne!(store.enqueue_desktop_video_urls(vec!["https://www.youtube.com/watch?v=k11video003".into()])
                .unwrap()["results"][0]["status"], "queued");
            eprintln!("K11 confirmed network delete ok");
        } else {
            eprintln!("K11 confirmed network delete not applicable: the root is local");
        }

        // 4. A deleted video is downloaded again only on request, into the folder of its file.
        assert_ne!(store.enqueue_desktop_video_urls(vec!["https://www.youtube.com/watch?v=k11video002".into()])
            .unwrap()["results"][0]["status"], "queued");
        let receipt = store.desktop_manual_deleted_redownload(paths, &["k11first".into()], None).unwrap();
        let receipt = serde_json::to_value(&receipt).unwrap();
        assert_eq!(receipt["results"][0]["outcome"], "queued", "{receipt}");
        let work = claim_next_single(store, paths, "youtube_single").expect("the requested redownload is claimed");
        assert_eq!(crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap(), library);
        store.cancel_trial_work(&work.id).unwrap();
        eprintln!("K11 operator-deleted redownload ok");

        // 5. A video removed from a playlist is queued again only by its restore.
        let playlist = store.desktop_save_youtube_subscription(paths, serde_json::from_value(json!({
            "title":"playlist","source_url":"https://www.youtube.com/playlist?list=PLk11","active":true,
            "use_browser_cookies":false,"output_dir_override":text(&saved),"group_ids":[],
        })).unwrap(), false).unwrap().subscription.id;
        store.query(
            "CREATE provider_subscription_item:k11 SET service='youtube', subscription_id=$id, media_id='k11video004',
                source_url='https://www.youtube.com/watch?v=k11video004', title='removed', state='discovered', discovered_at_ms=1 RETURN NONE;",
            json!({"id":playlist})).unwrap();
        let removed = store.desktop_playlist_exclude_selected("youtube", &playlist, &["k11video004".into()]).unwrap();
        assert_eq!(serde_json::to_value(&removed).unwrap()["results"][0]["outcome"], "removed");
        let event = store.desktop_playlist_exclusion_page("youtube", &playlist, "", true, 0, 10).unwrap().items[0].event_id;
        assert_eq!(store.enqueue_desktop_video_urls(vec!["https://www.youtube.com/watch?v=k11video004".into()])
            .unwrap()["results"][0]["status"], "playlist_excluded");
        let restored = store.desktop_playlist_restore_selected_in(paths, "youtube", &playlist,
            serde_json::from_value(json!([{"media_id":"k11video004","event_id":event}])).unwrap()).unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap()["results"][0]["outcome"], "queued");
        let work = claim_next_single(store, paths, "youtube_recurring").expect("the restore is claimed");
        assert_eq!(work.params["playlist_restore_event_id"].as_i64(), event);
        let output = crate::surreal_trial_workers::installed_output_for_test(store, paths, &work).unwrap();
        assert!(output.starts_with(&created.run), "{} is outside this run", output.display());
        created.adopt_folder(&output);
        store.cancel_trial_work(&work.id).unwrap();
        eprintln!("K11 playlist restore ok, into {}", output.display());
    });
}
