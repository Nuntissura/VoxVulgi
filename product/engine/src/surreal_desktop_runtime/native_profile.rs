//! Creates the SurrealDB store of a profile that has never held a database (WP-0354-MT-01).
//! No SQLite file is created, opened or read here.

use std::{fs, io, path::Path, sync::Arc};

use serde_json::json;

use super::{
    NEW_STORE_START_TIMEOUT, read_activation, read_credentials, require_owned_dir, sign_in_owned, verify_storage_tree,
    OwnedServer,
};
use crate::{
    surreal_desktop_bootstrap::{self as bootstrap, NativeProfileSeed},
    surreal_trial::SurrealTrial,
};

/// Written before anything else, so an interrupted creation is resumed natively instead of
/// being mistaken for a profile that needs the SQLite migration.
const STAGE_NAME: &str = "surreal_native_bootstrap.json";
const CREDENTIALS_NAME: &str = "surreal_credentials.json";
const ACTIVATION_NAME: &str = "surreal_activation.json";

/// Any of these means the profile held, or is migrating from, an earlier database. The first
/// eight are the clean-profile rule the desktop has always applied; a leftover migration stage
/// is added so a new store is never created beside one.
const EARLIER_DATABASE_TRACES: [&str; 9] = [
    ACTIVATION_NAME, "surrealkv", "sqlite_backup", "snapshot_receipt.json", "surreal_migration_stage",
    "db/app.sqlite", "db/app.sqlite-wal", "db/app.sqlite-shm", "db/app.sqlite-journal",
];
/// Entries a native creation never produces; with a native stage they are a conflict.
const SQLITE_TRACES: [&str; 7] = [
    "sqlite_backup", "snapshot_receipt.json", "surreal_migration_stage",
    "db/app.sqlite", "db/app.sqlite-wal", "db/app.sqlite-shm", "db/app.sqlite-journal",
];

fn present(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("Could not inspect the profile before first launch: {error}")),
    }
}

/// True when this profile must be created natively: it has no trace of any earlier database,
/// or a native creation was started and has not been activated yet.
pub(super) fn pending(profile: &Path) -> Result<bool, String> {
    if present(&profile.join(STAGE_NAME))? {
        for name in SQLITE_TRACES {
            if present(&profile.join(name))? {
                return Err("A new SurrealDB profile unexpectedly contains SQLite migration files".into());
            }
        }
        return Ok(true);
    }
    for name in EARLIER_DATABASE_TRACES {
        if present(&profile.join(name))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn write_new(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let failed = |error: io::Error| format!("Could not initialize a new profile: {error}");
    let pending = path.with_extension("partial");
    let _ = fs::remove_file(&pending);
    let body = serde_json::to_vec(value).map_err(|error| failed(error.into()))?;
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&pending).map_err(failed)?;
    io::Write::write_all(&mut file, &body).and_then(|()| file.sync_all()).map_err(failed)?;
    drop(file);
    fs::rename(&pending, path).map_err(failed)
}

fn random_hex(bytes: usize) -> String {
    let mut value = String::new();
    while value.len() < bytes * 2 {
        value.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    value.truncate(bytes * 2);
    value
}

/// Creates the store, its credentials and its activation. Every step is repeatable, so a
/// creation interrupted at any point completes on the next launch.
pub(super) fn create(profile: &Path, cli: &Path, seed: &NativeProfileSeed) -> Result<(), String> {
    let stage = profile.join(STAGE_NAME);
    if !present(&stage)? {
        write_new(&stage, &json!({"format_version": 1, "origin": bootstrap::ORIGIN}))?;
    }
    let credentials = profile.join(CREDENTIALS_NAME);
    if !present(&credentials)? {
        write_new(&credentials, &json!({
            "user": format!("trial_{}", random_hex(12)),
            "password": random_hex(32),
            "nonce": random_hex(16),
        }))?;
    }
    let credentials = read_credentials(profile)?;
    let storage = profile.join("surrealkv");
    if present(&storage)? {
        let storage = require_owned_dir(&storage)?;
        verify_storage_tree(&storage).map_err(|_| "SurrealDB storage contains an unsupported link or entry")?;
    }
    let temporary = profile.join("surreal_temporary");
    match fs::create_dir(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("Could not create isolated SurrealDB temporary directory".into()),
    }
    let temporary = require_owned_dir(&temporary)?;
    verify_storage_tree(&temporary).map_err(|_| "SurrealDB temporary directory contains an unsupported link or entry")?;

    let mut process = OwnedServer::start_initial(cli, profile, &credentials.user, &credentials.password)
        .map_err(|error| format!("Could not start isolated SurrealDB: {error}"))?;
    let nonce = credentials.nonce.clone();
    let content_sha256 = {
        let authentication = sign_in_owned(&process, credentials, NEW_STORE_START_TIMEOUT)?;
        let store = SurrealTrial::connect_owned_for_bootstrap(Arc::new(authentication), nonce)?;
        bootstrap::apply(&store, seed)?
    };
    // The activation below is only written once the server has flushed and exited cleanly.
    process.shutdown()?;
    drop(process);

    let marker = profile.join(ACTIVATION_NAME);
    if !present(&marker)? {
        write_new(&marker, &json!({
            "format_version": 1, "status": "ready", "origin": bootstrap::ORIGIN,
            "snapshot_sha256": content_sha256,
        }))?;
    }
    if !read_activation(&marker)?.is_some_and(|activation| {
        activation.native() == Ok(true) && activation.snapshot_sha256 == content_sha256
    }) {
        return Err("New SurrealDB profile activation was not stored".into());
    }
    discard_stage(profile);
    Ok(())
}

/// The stage only matters until the activation exists; a leftover one is removed on any launch.
pub(super) fn discard_stage(profile: &Path) {
    let _ = fs::remove_file(profile.join(STAGE_NAME));
}

#[cfg(test)]
pub(super) mod tests {
    use std::{collections::BTreeSet, path::PathBuf, time::Duration};

    use serde_json::{Map, Value};

    use super::*;
    #[cfg(not(feature = "surreal_only"))]
    use crate::surreal_desktop_bootstrap::tests::{check_frozen_snapshot, empty_sqlite_profile};
    use crate::{
        cmd, paths::AppPaths,
        surreal_desktop_bootstrap::tests::{index_names, ROOT_PLACEHOLDER},
        surreal_desktop_runtime::{local_profile, DesktopSurrealRuntime},
    };

    pub(in crate::surreal_desktop_runtime) fn python() -> PathBuf {
        std::env::var_os("VOXVULGI_TEST_PYTHON").map_or_else(|| PathBuf::from("python"), PathBuf::from)
    }

    pub(in crate::surreal_desktop_runtime) fn tooling() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/tooling")
    }

    #[test]
    fn only_a_profile_without_an_earlier_database_is_created_natively() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path();
        assert_eq!(pending(path), Ok(true));
        fs::create_dir(path.join("db")).unwrap();
        fs::write(path.join("surreal_runtime.lock"), b"").unwrap();
        assert_eq!(pending(path), Ok(true), "an empty database folder is not a database");
        for trace in EARLIER_DATABASE_TRACES {
            let entry = path.join(trace);
            fs::write(&entry, b"earlier").unwrap();
            assert_eq!(pending(path), Ok(false), "{trace}");
            fs::remove_file(&entry).unwrap();
        }
        // An interrupted native creation is resumed even though its store already exists.
        fs::write(path.join(STAGE_NAME), b"{}").unwrap();
        fs::create_dir(path.join("surrealkv")).unwrap();
        assert_eq!(pending(path), Ok(true));
        for trace in SQLITE_TRACES {
            let entry = path.join(trace);
            fs::write(&entry, b"earlier").unwrap();
            assert!(pending(path).is_err(), "{trace}");
            fs::remove_file(&entry).unwrap();
        }
    }

    fn pinned_server() -> PathBuf {
        std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
            PathBuf::from,
        )
    }

    /// A fresh temporary profile that provably does not overlap installed application data.
    fn isolated_profile() -> tempfile::TempDir {
        let profile = tempfile::tempdir().unwrap();
        local_profile(profile.path()).expect("test profiles must be isolated from installed data");
        profile
    }

    /// Runs the unchanged first-launch migration program the desktop embeds.
    fn migrate_with_python(profile: &Path, cli: &Path) -> Result<(), String> {
        let program = tempfile::tempdir().map_err(|error| error.to_string())?;
        for name in ["surreal_first_launch.py", "voxvulgi_surreal_full_transfer.py",
            "voxvulgi_surreal_transfer_schema.py", "voxvulgi_surreal_migration_server.py"]
        {
            fs::copy(tooling().join(name), program.path().join(name)).map_err(|error| error.to_string())?;
        }
        let mut command = cmd::command(python());
        command.args(["-I", "-B", "-u"]).arg(program.path().join("surreal_first_launch.py"))
            .arg("--profile").arg(profile).arg("--surreal-cli").arg(cli).arg("--installed-migration")
            .current_dir(profile).stdin(std::process::Stdio::null());
        let output = cmd::run_owned_output(&mut command, Duration::from_secs(900), || false)
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(())
    }

    /// Every table definition, index definition and row of the store, with rows in key order.
    fn store_state(runtime: &DesktopSurrealRuntime) -> Value {
        let store = runtime.store();
        let database = store.query("INFO FOR DB;", json!({})).unwrap().remove(0);
        let mut tables = Map::new();
        for name in database["tables"].as_object().unwrap().keys() {
            let mut result = store.query(
                &format!("INFO FOR TABLE {name}; SELECT *, <string> record::id(id) AS vv_key FROM {name};"),
                json!({}),
            ).unwrap();
            let mut rows = result.remove(1);
            rows.as_array_mut().unwrap().sort_by_key(|row| row["vv_key"].as_str().unwrap().to_owned());
            tables.insert(name.clone(), json!({"definition": result.remove(0), "rows": rows}));
        }
        let mut index_status = Map::new();
        for (name, table) in index_names() {
            let info = store.query(&format!("INFO FOR INDEX {name} ON {table};"), json!({})).unwrap().remove(0);
            index_status.insert(name.to_string(), info["building"]["status"].clone());
        }
        json!({"database": database, "tables": tables, "index_status": index_status})
    }

    fn manifest_keys(state: &Value) -> BTreeSet<String> {
        state["tables"]["vv_migration"]["rows"][0].as_object().unwrap().keys().cloned().collect()
    }

    /// Removes only what must differ between two profiles: the random owner nonce, the creation
    /// time of the default library, and the verification fields that describe a SQLite source.
    fn comparable(mut state: Value) -> Value {
        let owner = &mut state["tables"]["trial_profile"]["rows"][0];
        assert_eq!(owner["nonce"].as_str().unwrap().len(), 32);
        owner["nonce"] = json!("<nonce>");
        let library = &mut state["tables"]["video_library"]["rows"][0];
        assert!(library["created_at_ms"].as_i64().unwrap() > 0);
        assert_eq!(library["created_at_ms"], library["updated_at_ms"]);
        library["created_at_ms"] = json!(0);
        library["updated_at_ms"] = json!(0);
        let manifest = state["tables"]["vv_migration"]["rows"][0].as_object_mut().unwrap();
        assert_eq!(manifest["source_sha256"].as_str().unwrap().len(), 64);
        for field in ["source_sha256", "application_id", "encoding", "schema", "sqlite_sequence", "origin"] {
            manifest.remove(field);
        }
        state
    }

    fn sqlite_entries(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name.contains("sqlite") || name == "snapshot_receipt.json" || name == "surreal_migration_stage" {
                    found.push(entry.path());
                }
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                }
            }
        }
        found
    }

    fn start_native(profile: &Path, cli: &Path, seed: Option<NativeProfileSeed>) -> DesktopSurrealRuntime {
        DesktopSurrealRuntime::start_installed_with_migration(
            profile, cli,
            || seed.ok_or_else(|| "an activated profile must not be created again".to_string()),
            |_, _| Err("a new profile must not run the SQLite migration".into()),
        ).unwrap()
    }

    /// Frozen store of an empty schema-v68 SQLite database converted by the unchanged migration:
    /// its receipt row count, the fields of its verification record and its `comparable` state
    /// with the default video library root replaced by `ROOT_PLACEHOLDER`. It was generated once,
    /// while SQLite still built, by
    /// `wp0354_delete_in_mt05_migrated_store_snapshot_equals_a_migrated_empty_sqlite_profile`.
    const MIGRATED_EMPTY_STORE: &str =
        include_str!("../surreal_desktop_bootstrap_fixture/migrated_empty_sqlite_v68_store.json");

    /// The default video library root a profile directory resolves, as it is stored.
    fn default_root(profile: &Path) -> String {
        crate::video_libraries::default_video_library_root(&AppPaths::new(profile.to_path_buf()))
            .unwrap().to_string_lossy().to_string()
    }

    /// `comparable`, with the profile-specific default video library root made portable.
    fn portable(state: Value, root: &str) -> Value {
        let mut state = comparable(state);
        let library = &mut state["tables"]["video_library"]["rows"][0];
        assert_eq!(library["root_path"], json!(root));
        library["root_path"] = json!(ROOT_PLACEHOLDER);
        state
    }

    /// WP-0354: DELETE IN MT-05 together with `rusqlite`. Regenerates the frozen migrated store
    /// from a real empty SQLite database and the unchanged migration, and requires it to equal
    /// the checked-in file, so the snapshot cannot drift while SQLite still builds.
    /// Needs the pinned SurrealDB server (staged under the desktop sources or named by
    /// `VOXVULGI_SURREALDB_EXE`) and Python 3.11+ (`python`, or `VOXVULGI_TEST_PYTHON`).
    #[cfg(not(feature = "surreal_only"))]
    #[test]
    #[ignore = "starts the pinned SurrealDB server and the Python migration"]
    fn wp0354_delete_in_mt05_migrated_store_snapshot_equals_a_migrated_empty_sqlite_profile() {
        let cli = pinned_server();

        // Reference: an empty schema-v68 SQLite database converted by the unchanged migration.
        let source = tempfile::tempdir().unwrap();
        let source_paths = empty_sqlite_profile(source.path());
        let migrated_profile = isolated_profile();
        fs::create_dir(migrated_profile.path().join("db")).unwrap();
        {
            let origin = rusqlite::Connection::open_with_flags(
                source_paths.db_dir().join("app.sqlite"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ).unwrap();
            let mut copy = rusqlite::Connection::open(migrated_profile.path().join("db/app.sqlite")).unwrap();
            rusqlite::backup::Backup::new(&origin, &mut copy).unwrap()
                .run_to_completion(256, Duration::ZERO, None).unwrap();
        }
        let mut migrated = DesktopSurrealRuntime::start_installed_with_migration(
            migrated_profile.path(), &cli,
            || Err("a profile that holds SQLite must not be created natively".into()),
            migrate_with_python,
        ).unwrap();
        let migrated_state = store_state(&migrated);
        let migrated_receipt = migrated.migration().row_count;
        migrated.shutdown().unwrap();
        drop(migrated);
        assert!(migrated_profile.path().join("sqlite_backup/legacy_app.sqlite").is_file());

        let manifest_keys: Vec<String> = manifest_keys(&migrated_state).into_iter().collect();
        check_frozen_snapshot("migrated_empty_sqlite_v68_store.json", MIGRATED_EMPTY_STORE, &json!({
            "about": "WP-0354 frozen SurrealDB store of an empty schema-v68 SQLite database converted by the \
unchanged migration. Generated by the test \
wp0354_delete_in_mt05_migrated_store_snapshot_equals_a_migrated_empty_sqlite_profile; not edited by hand. \
<default_video_library_root> stands for the profile-specific default video library root.",
            "row_count": migrated_receipt,
            "manifest_keys": manifest_keys,
            "state": portable(migrated_state, &default_root(source.path())),
        }));
    }

    /// Needs the pinned SurrealDB server (staged under the desktop sources or named by
    /// `VOXVULGI_SURREALDB_EXE`).
    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn native_profile_equals_a_migrated_empty_sqlite_profile() {
        let cli = pinned_server();

        // Reference: the frozen store of an empty schema-v68 SQLite database converted by the
        // unchanged migration.
        let reference: Value = serde_json::from_str(MIGRATED_EMPTY_STORE).unwrap();
        let migrated_keys: BTreeSet<String> = reference["manifest_keys"].as_array().unwrap().iter()
            .map(|key| key.as_str().unwrap().to_string()).collect();

        // Subject: a profile with no database at all.
        let native_profile = isolated_profile();
        let seed = NativeProfileSeed::for_paths(&AppPaths::new(native_profile.path().to_path_buf())).unwrap();
        let mut native = start_native(native_profile.path(), &cli, Some(seed));
        let native_state = store_state(&native);
        let native_sha256 = native.migration().source_sha256.clone();
        assert_eq!(json!(native.migration().row_count), reference["row_count"]);
        native.shutdown().unwrap();
        drop(native);

        assert_eq!(sqlite_entries(native_profile.path()), Vec::<PathBuf>::new(), "a new profile must hold no SQLite file");
        assert!(!native_profile.path().join(STAGE_NAME).exists());
        let only_migrated: BTreeSet<String> =
            ["application_id", "encoding", "schema", "sqlite_sequence"].map(String::from).into();
        let native_keys = manifest_keys(&native_state);
        assert_eq!(migrated_keys.difference(&native_keys).cloned().collect::<BTreeSet<_>>(), only_migrated);
        assert_eq!(native_keys.difference(&migrated_keys).cloned().collect::<Vec<_>>(), ["origin"]);
        assert_eq!(native_state["tables"].as_object().unwrap().len(), 76);
        assert!(native_state["index_status"].as_object().unwrap().values().all(|status| status == "ready"));
        let expected = &reference["state"];
        let actual = portable(native_state.clone(), &default_root(native_profile.path()));
        for (table, state) in expected["tables"].as_object().unwrap() {
            assert_eq!(actual["tables"][table], *state, "table {table}");
        }
        assert_eq!(actual, *expected);

        // An activated native profile reopens through both start paths without its creator.
        let mut reopened = start_native(native_profile.path(), &cli, None);
        assert_eq!(store_state(&reopened), native_state);
        reopened.shutdown().unwrap();
        drop(reopened);
        let mut rehearsal = DesktopSurrealRuntime::start(native_profile.path(), &cli).unwrap();
        assert_eq!(store_state(&rehearsal), native_state);
        rehearsal.shutdown().unwrap();
        drop(rehearsal);

        // Interrupted after the store was written but before activation: the next launch
        // finishes the same profile and neither rewrites nor duplicates a row.
        fs::write(native_profile.path().join(STAGE_NAME), br#"{"format_version":1,"origin":"native_bootstrap"}"#).unwrap();
        fs::remove_file(native_profile.path().join(ACTIVATION_NAME)).unwrap();
        let later = NativeProfileSeed::for_paths(&AppPaths::new(native_profile.path().to_path_buf())).unwrap();
        let mut resumed = start_native(native_profile.path(), &cli, Some(later));
        assert_eq!(store_state(&resumed), native_state);
        assert_eq!(resumed.migration().source_sha256, native_sha256);
        resumed.shutdown().unwrap();
        drop(resumed);
        assert!(!native_profile.path().join(STAGE_NAME).exists());
        assert_eq!(sqlite_entries(native_profile.path()), Vec::<PathBuf>::new());
    }
}
