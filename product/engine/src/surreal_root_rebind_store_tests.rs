//! WP-0354 R3: the refusal and recovery cases of the SQLite root-rebind suite
//! (`root_rebind_sqlite.rs` at 5a1d555), run against the SurrealDB implementation on a real store.
//!
//! One `#[ignore]`d test starts the pinned `surreal.exe` once and runs every case on its own
//! temporary folder and its own profile configuration, clearing the store's rows between cases:
//!
//! `cargo test --lib root_rebind_store_tests -- --ignored --nocapture`
//!
//! Nothing outside the temporary directory is written.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use serde_json::{json, Value};

use super::*;
use crate::config::FeatureStorageRootsConfig;
use crate::root_rebind::{load_root_aliases, RootAliasesConfig};
use crate::surreal_desktop_runtime::{DesktopSurrealRuntime, NativeProfileSeed};

fn pinned_server() -> PathBuf {
    std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
        PathBuf::from,
    )
}

fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// One case: its own folder with an old and a target root, its own profile configuration, and
/// the shared store emptied of the rows a rebind reads.
struct Case<'a> {
    store: &'a SurrealTrial,
    paths: AppPaths,
    old: PathBuf,
    target: PathBuf,
    old_text: String,
    target_text: String,
}

impl<'a> Case<'a> {
    fn new(store: &'a SurrealTrial, root: &Path, name: &str) -> Self {
        store.query(
            "DEFINE TABLE IF NOT EXISTS trial_worker_ticket SCHEMALESS;
             DELETE library_item RETURN NONE; DELETE job RETURN NONE; DELETE video_library RETURN NONE;
             DELETE youtube_subscription RETURN NONE; DELETE instagram_subscription RETURN NONE;
             DELETE trial_worker_ticket RETURN NONE;",
            json!({}),
        ).unwrap();
        let dir = root.join(name);
        let paths = AppPaths::new(dir.join("app"));
        paths.ensure_dirs().unwrap();
        let (old, target) = (dir.join("old"), dir.join("target"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&target).unwrap();
        let (old_text, target_text) = (plain(&old), plain(&target));
        let (old, target) = (PathBuf::from(&old_text), PathBuf::from(&target_text));
        Self { store, paths, old, target, old_text, target_text }
    }

    /// The same bytes under both roots, and a library row for the old-root file.
    fn media(&self, name: &str, bytes: &[u8]) {
        fs::write(self.old.join(name), bytes).unwrap();
        fs::write(self.target.join(name), bytes).unwrap();
        self.library_item(&format!("item-{name}"), &plain(&self.old.join(name)));
    }

    fn library_item(&self, id: &str, media_path: &str) {
        self.store.query(
            "CREATE type::record('library_item', $id) CONTENT $item RETURN NONE;",
            json!({"id": id, "item": {
                "vv_id": id, "created_at_ms": 1, "source_type": "local_file", "source_uri": format!("file://{id}"),
                "title": id, "media_path": media_path, "file_status": "available", "library_id": "default",
            }}),
        ).unwrap();
    }

    fn video_library(&self, id: &str, root_path: &str) {
        self.store.query(
            "CREATE type::record('video_library', $id) CONTENT $row RETURN NONE;",
            json!({"id": id, "row": {
                "vv_id": id, "name": "Library", "root_path": root_path, "active": 1, "kind": "custom",
                "created_at_ms": 1, "updated_at_ms": 1,
            }}),
        ).unwrap();
    }

    fn job(&self, id: &str, status: &str, params: Value) {
        self.store.query(
            "CREATE type::record('job', $id) CONTENT $row RETURN NONE;",
            json!({"id": id, "row": {
                "vv_id": id, "type": "download_direct_url", "status": status, "progress": 0,
                "params_json": params.to_string(), "created_at_ms": 1, "logs_path": "log",
            }}),
        ).unwrap();
    }

    fn field(&self, table: &str, id: &str, field: &str) -> String {
        let rows = self.store.query(
            &format!("SELECT VALUE {field} FROM {table} WHERE vv_id = $id;"), json!({"id": id}),
        ).unwrap();
        rows[0][0].as_str().unwrap_or_default().to_owned()
    }

    fn feature_video_root(&self, root: &str) {
        crate::config::save_feature_storage_roots_config(&self.paths, &FeatureStorageRootsConfig {
            video_root: Some(root.to_owned()), ..FeatureStorageRootsConfig::default()
        }).unwrap();
    }

    fn prepare(&self, evidence: &[RootIdentityEvidence]) -> Result<SurrealRootRebindReceipt> {
        self.store.desktop_root_rebind_prepare(&self.paths, &self.old_text, &self.target, evidence, &AtomicBool::new(false))
    }

    fn apply(&self, id: &str) -> Result<SurrealRootRebindReceipt> {
        self.store.desktop_root_rebind_apply(&self.paths, id, &AtomicBool::new(false))
    }

    fn rollback(&self, id: &str) -> Result<SurrealRootRebindReceipt> {
        self.store.desktop_root_rebind_rollback(&self.paths, id)
    }

    fn status(&self, id: &str) -> String {
        read_v5_receipt(&self.paths, id).unwrap().receipt.status
    }

    fn aliases(&self) -> RootAliasesConfig {
        load_root_aliases(&self.paths).unwrap()
    }

    fn save_aliases(&self, config: &RootAliasesConfig) {
        let text = format!("{}\n", serde_json::to_string_pretty(config).unwrap());
        persistence::atomic_write_text(&self.paths.root_aliases_config_path(), &text).unwrap();
    }

    fn write_database(&self, changes: &[RootRebindRowChange], forward: bool) {
        if self.store.root_rebind_write_changes(changes, forward, None, &no_observer).is_err() {
            panic!("recorded store rows could not be written");
        }
    }

    /// A rebind applied to the end on one library root and one library file.
    fn applied(&self) -> SurrealRootRebindReceipt {
        self.video_library("lib", &self.old_text);
        self.media("identity.mp4", b"identity");
        let receipt = self.prepare(&[requested("identity.mp4")]).unwrap();
        let applied = self.apply(&receipt.receipt.id).unwrap();
        assert_eq!((applied.receipt.status.as_str(), applied.receipt.phase.as_str()), ("applied", "alias_activated"));
        applied
    }
}

fn requested(relative_path: &str) -> RootIdentityEvidence {
    RootIdentityEvidence {
        relative_path: relative_path.to_string(),
        expected_bytes: None,
        observed_bytes: 0,
        expected_sample_sha256: None,
        observed_sample_sha256: String::new(),
    }
}

fn refused<T>(result: Result<T>, what: &str) -> String {
    match result {
        Ok(_) => panic!("{what}"),
        Err(error) => error.to_string(),
    }
}

// --- startup: completed receipts ------------------------------------------------------------

fn startup_completed_rebind_uses_no_store_write_or_receipt_publication(case: &Case) {
    let receipt = case.applied();
    let receipt_path = root_rebind::validated_receipt_path(&case.paths, &receipt.receipt.id).unwrap();
    let receipt_before = fs::read(&receipt_path).unwrap();
    let alias_before = fs::read(case.paths.root_aliases_config_path()).unwrap();
    let rows_before = case.field("video_library", "lib", "root_path");
    let steps = AtomicUsize::new(0);
    let reconciled = case.store.desktop_root_rebind_recover_observed(&case.paths, &|_| {
        steps.fetch_add(1, AtomicOrdering::SeqCst);
        false
    }).unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!((reconciled[0]["id"].as_str(), reconciled[0]["status"].as_str()),
        (Some(receipt.receipt.id.as_str()), Some("applied")));
    assert_eq!(steps.load(AtomicOrdering::SeqCst), 0, "a completed receipt must reach no durable step");
    assert_eq!(fs::read(&receipt_path).unwrap(), receipt_before);
    assert_eq!(fs::read(case.paths.root_aliases_config_path()).unwrap(), alias_before);
    assert_eq!(case.field("video_library", "lib", "root_path"), rows_before);
}

fn startup_completed_rebind_requires_every_exact_alias_field_and_current_schema(case: &Case) {
    let receipt = case.applied();
    let id = receipt.receipt.id.clone();
    assert!(completed_v5_receipt(&case.paths, &id).unwrap().is_some());
    let aliases = case.aliases();
    let expected = aliases.aliases[0].clone();
    let mut mismatches = Vec::new();
    let mut changed = expected.clone();
    changed.id.push_str("-other");
    mismatches.push(changed);
    let mut changed = expected.clone();
    changed.from_root.push_str("-other");
    mismatches.push(changed);
    let mut changed = expected.clone();
    changed.to_root.push_str("-other");
    mismatches.push(changed);
    let mut changed = expected.clone();
    changed.verified_at_ms += 1;
    mismatches.push(changed);
    let mut changed = expected.clone();
    changed.status = "inactive".to_string();
    mismatches.push(changed);
    let mut changed = expected.clone();
    changed.receipt_path.push_str("-other");
    mismatches.push(changed);
    for changed in mismatches {
        let mut config = aliases.clone();
        config.aliases = vec![changed.clone()];
        case.save_aliases(&config);
        assert!(completed_v5_receipt(&case.paths, &id).unwrap().is_none(), "mismatched alias must recover: {changed:?}");
    }
    let mut config = aliases.clone();
    config.schema_version += 1;
    case.save_aliases(&config);
    assert!(completed_v5_receipt(&case.paths, &id).unwrap_or(None).is_none());
    let mut duplicate = expected;
    duplicate.status = "inactive".to_string();
    let mut config = aliases.clone();
    config.aliases.push(duplicate);
    case.save_aliases(&config);
    assert!(completed_v5_receipt(&case.paths, &id).unwrap_or(None).is_none());
    case.save_aliases(&aliases);
    assert!(completed_v5_receipt(&case.paths, &id).unwrap().is_some());

    // The durable receipt decides, not a stale listing: schema, phase and status must all be final.
    for field in ["schema", "phase", "status", "rolling_back"] {
        let mut changed = receipt.clone();
        match field {
            "schema" => changed.receipt.schema_version -= 1,
            "phase" => changed.receipt.phase = "alias_activating".to_string(),
            "status" => changed.receipt.status = "applying".to_string(),
            _ => changed.receipt.status = "rolling_back".to_string(),
        }
        write_receipt(&case.paths, &changed).unwrap();
        assert!(completed_v5_receipt(&case.paths, &id).unwrap().is_none(), "{field}");
    }
    write_receipt(&case.paths, &receipt).unwrap();
}

fn startup_completed_rebind_repairs_missing_or_mismatched_alias_with_original_guards(case: &Case) {
    let receipt = case.applied();
    let aliases = case.aliases();
    for missing in [true, false] {
        let mut config = aliases.clone();
        if missing {
            config.aliases.clear();
        } else {
            config.aliases[0].receipt_path.push_str("-stale");
        }
        case.save_aliases(&config);
        assert!(completed_v5_receipt(&case.paths, &receipt.receipt.id).unwrap().is_none());
        let reconciled = case.store.desktop_root_rebind_recover(&case.paths).unwrap();
        assert_eq!(reconciled.len(), 1);
        assert_eq!(reconciled[0]["status"].as_str(), Some("applied"));
        assert_eq!(case.aliases(), aliases);
    }
    assert_eq!(case.field("library_item", "item-identity.mp4", "media_path"), plain(&case.old.join("identity.mp4")));
}

// --- dry run ---------------------------------------------------------------------------------

fn queued_destination_dry_run_counts_jobs_not_matching_input_strings(case: &Case) {
    case.job("destination-match", "queued", json!({"output_dir": r"C:\old\downloads", "path": r"C:\old\input.mp4"}));
    case.job("input-only", "queued", json!({
        "output_dir": r"E:\other", "path": r"C:\old\input.mp4", "pipeline": {"source_path": r"C:\old\nested.mp4"},
    }));
    case.job("not-queued", "running", json!({"output_dir": r"C:\old\downloads"}));
    let dry_run = case.store.desktop_root_rebind_dry_run(&case.paths, r"C:\old").unwrap();
    assert_eq!(dry_run.queued_destination_matches, 1);
    assert_eq!(dry_run.running_destination_matches, 1);
    assert_eq!(dry_run.running_destination_job_ids, vec!["not-queued".to_string()]);
}

// --- running jobs ----------------------------------------------------------------------------

fn apply_and_rollback_refuse_affected_running_jobs_without_partial_publication(case: &Case) {
    case.media("identity.bin", b"same");
    let receipt = case.prepare(&[requested("identity.bin")]).unwrap();
    let id = receipt.receipt.id.clone();
    let finish = |job: &str| {
        case.store.query("UPDATE type::record('job', $id) SET status = 'succeeded' RETURN NONE;", json!({"id": job})).unwrap();
    };

    case.job("running-before-apply", "running", json!({"output_dir": case.old_text}));
    let error = refused(case.apply(&id), "apply must refuse an affected in-flight writer");
    assert!(error.contains("running-before-apply"), "{error}");
    assert!(case.aliases().aliases.iter().all(|alias| alias.id != id));
    assert_eq!(case.status(&id), "prepared");
    let error = refused(case.prepare(&[requested("identity.bin")]), "prepare must refuse an affected in-flight writer");
    assert!(error.contains("running-before-apply"), "{error}");

    finish("running-before-apply");
    assert_eq!(case.apply(&id).unwrap().receipt.status, "applied");

    case.job("running-before-rollback", "running", json!({"output_dir": case.target_text}));
    let error = refused(case.rollback(&id), "rollback must refuse an affected in-flight writer");
    assert!(error.contains("running-before-rollback"), "{error}");
    assert!(case.aliases().aliases.iter().any(|alias| alias.id == id && alias.status == "active"));
    assert_eq!(case.status(&id), "applied");

    finish("running-before-rollback");
    assert_eq!(case.rollback(&id).unwrap().receipt.status, "rolled_back");
}

// --- crash resume ----------------------------------------------------------------------------

fn interrupted_rebind_resumes_without_rewriting_historical_library_paths(case: &Case) {
    case.video_library("lib", &case.old_text);
    case.media("legacy.mp4", b"identity");
    case.feature_video_root(&case.old_text);
    let receipt = case.prepare(&[requested("legacy.mp4")]).unwrap();
    let id = receipt.receipt.id.clone();

    // Crash: the store rows were written after the durable intent, before the phase receipt.
    let mut crashed = receipt.clone();
    crashed.receipt.status = "applying".to_string();
    crashed.receipt.phase = "database_applying".to_string();
    write_receipt(&case.paths, &crashed).unwrap();
    case.write_database(&receipt.receipt.affected_rows, true);
    assert_eq!(case.field("video_library", "lib", "root_path"), case.target_text);

    // Resume stops at the next crash: the feature config was written, its phase receipt was not.
    let stopped = case.store.desktop_root_rebind_apply_observed(&case.paths, &id, &AtomicBool::new(false), &|step| {
        if step == "apply:feature_config_written" { panic!("simulated crash after the feature config write") }
        false
    });
    let _ = stopped;
    unreachable!("the simulated crash must unwind");
}

fn interrupted_rebind_resume(case: &Case) {
    // The crash above unwinds out of apply; this wrapper catches it and continues the case.
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        interrupted_rebind_resumes_without_rewriting_historical_library_paths(case)
    }));
    let message = crash.err().and_then(|panic| panic.downcast_ref::<&str>().map(|text| text.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())).unwrap_or_default();
    assert!(message.contains("simulated crash"), "{message}");
    // The panic unwound through the operation lock; a poisoned lock would block recovery.
    root_rebind::ROOT_REBIND_OPERATION_LOCK.get().map(|lock| lock.clear_poison());
    case.store.writes.clear_poison();

    let listed = root_rebind::list_root_rebind_receipts(&case.paths).unwrap();
    assert_eq!(listed.len(), 1);
    let id = listed[0].id.clone();
    assert_eq!((listed[0].status.as_str(), listed[0].phase.as_str()), ("applying", "feature_config_applying"));
    assert_eq!(crate::config::load_feature_storage_roots_config(&case.paths).unwrap().video_root, Some(case.target_text.clone()));

    let reconciled = case.store.desktop_root_rebind_recover(&case.paths).unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0]["status"].as_str(), Some("applied"));
    let legacy_path = plain(&case.old.join("legacy.mp4"));
    assert_eq!(case.field("library_item", "item-legacy.mp4", "media_path"), legacy_path);
    assert_eq!(case.field("video_library", "lib", "root_path"), case.target_text);

    assert_eq!(case.rollback(&id).unwrap().receipt.status, "rolled_back");
    assert_eq!(case.rollback(&id).unwrap().receipt.status, "rolled_back");
    assert!(case.aliases().aliases.is_empty());
    assert_eq!(case.field("video_library", "lib", "root_path"), case.old_text);
    assert_eq!(crate::config::load_feature_storage_roots_config(&case.paths).unwrap().video_root, Some(case.old_text.clone()));
    assert_eq!(case.field("library_item", "item-legacy.mp4", "media_path"), legacy_path);
}

// --- identity evidence -----------------------------------------------------------------------

fn identity_evidence_rejects_wrong_same_size_tree(case: &Case) {
    fs::write(case.old.join("identity.bin"), b"expected").unwrap();
    fs::write(case.target.join("identity.bin"), b"wrongone").unwrap();
    case.library_item("identity-item", &plain(&case.old.join("identity.bin")));
    let error = refused(case.prepare(&[requested("identity.bin")]), "same-size wrong content must not prove root identity");
    assert!(error.contains("sampled content mismatch"), "{error}");
    assert!(root_rebind::list_root_rebind_receipts(&case.paths).unwrap().is_empty());
}

fn identity_evidence_rejects_target_self_attestation_without_readable_old_root(case: &Case) {
    fs::remove_dir_all(&case.old).unwrap();
    fs::write(case.target.join("identity.bin"), b"identity").unwrap();
    let target_hash = root_rebind::sampled_content_sha256(&case.target.join("identity.bin")).unwrap();
    let error = refused(case.prepare(&[RootIdentityEvidence {
        expected_sample_sha256: Some(target_hash.clone()),
        observed_sample_sha256: target_hash,
        ..requested("identity.bin")
    }]), "target self-attestation must not replace canonical old-root evidence");
    assert!(error.contains("old root is unavailable"), "{error}");
}

fn identity_evidence_requires_unique_deterministic_bounded_library_coverage(case: &Case) {
    for name in ["a.mp4", "b.mp4", "c.mp4", "d.mp4"] {
        case.media(name, format!("canonical-{name}").as_bytes());
    }
    let arbitrary = refused(case.prepare(&[requested("b.mp4")]), "one caller-selected file cannot replace deterministic coverage");
    assert!(arbitrary.contains("exactly cover"), "{arbitrary}");
    let repeated = refused(case.prepare(&[requested("a.mp4"), requested("a.mp4"), requested("d.mp4")]),
        "repeated evidence must be refused");
    assert!(repeated.contains("repeated canonical path"), "{repeated}");
    let receipt = case.prepare(&[]).expect("engine-selected first/middle/last canonical coverage");
    assert_eq!(receipt.receipt.identity_evidence.iter().map(|entry| entry.relative_path.as_str()).collect::<Vec<_>>(),
        vec!["a.mp4", "c.mp4", "d.mp4"]);
}

// --- rollback --------------------------------------------------------------------------------

fn rollback_restores_only_receipted_rows_and_preserves_preexisting_destination_rows(case: &Case) {
    case.media("identity.bin", b"identity");
    let text = |path: PathBuf| plain(&path);
    case.job("move-me", "queued", json!({
        "output_dir": text(case.old.join("downloads")), "input_path": text(case.old.join("source.mp4")),
    }));
    case.job("already-there", "queued", json!({
        "output_dir": text(case.target.join("downloads")), "input_path": text(case.old.join("must-not-be-rewritten.mp4")),
    }));
    let receipt = case.prepare(&[requested("identity.bin")]).unwrap();
    assert!(receipt.receipt.affected_rows.iter().any(|row| row.row_id == "move-me"));
    assert!(!receipt.receipt.affected_rows.iter().any(|row| row.row_id == "already-there"));
    case.apply(&receipt.receipt.id).unwrap();
    let moved: Value = serde_json::from_str(&case.field("job", "move-me", "params_json")).unwrap();
    assert_eq!(moved["output_dir"], json!(text(case.target.join("downloads"))));
    assert_eq!(moved["input_path"], json!(text(case.old.join("source.mp4"))), "only the typed destination moves");
    case.rollback(&receipt.receipt.id).unwrap();
    let moved: Value = serde_json::from_str(&case.field("job", "move-me", "params_json")).unwrap();
    let existing: Value = serde_json::from_str(&case.field("job", "already-there", "params_json")).unwrap();
    assert_eq!(moved["output_dir"], json!(text(case.old.join("downloads"))));
    assert_eq!(moved["input_path"], json!(text(case.old.join("source.mp4"))));
    assert_eq!(existing["output_dir"], json!(text(case.target.join("downloads"))));
    assert_eq!(existing["input_path"], json!(text(case.old.join("must-not-be-rewritten.mp4"))));
}

fn rollback_reconciles_side_effects_that_precede_receipt_updates_and_rechecks_rolled_back_state(case: &Case) {
    case.video_library("lib", &case.old_text);
    case.media("canonical.mp4", b"canonical-media");
    case.feature_video_root(&case.old_text);
    let receipt = case.prepare(&[requested("canonical.mp4")]).unwrap();
    let id = receipt.receipt.id.clone();
    let rows = &receipt.receipt.affected_rows;

    // Crash: every side effect is in place while the receipt still says "prepared".
    case.write_database(rows, true);
    root_rebind::apply_recorded_feature_change(&case.paths, rows, true).unwrap();
    root_rebind::activate_receipt_alias(&case.paths, &receipt.receipt).unwrap();
    assert_eq!(case.status(&id), "prepared");

    assert_eq!(case.rollback(&id).unwrap().receipt.status, "rolled_back");
    assert_eq!(case.field("video_library", "lib", "root_path"), case.old_text);
    root_rebind::verify_recorded_feature_state(&case.paths, rows, false).unwrap();
    assert!(case.aliases().aliases.iter().all(|entry| entry.id != id));

    // Rows rebound again behind a receipt that says rolled_back are set back, not trusted.
    case.write_database(rows, true);
    assert_eq!(case.field("video_library", "lib", "root_path"), case.target_text);
    assert_eq!(case.rollback(&id).unwrap().receipt.status, "rolled_back");
    assert_eq!(case.field("video_library", "lib", "root_path"), case.old_text);
}

// --- stale snapshot --------------------------------------------------------------------------

fn apply_rejects_database_rows_created_after_prepare_without_publishing_alias(case: &Case) {
    case.media("identity.mkv", b"identity");
    let receipt = case.prepare(&[]).unwrap();
    case.video_library("late-library", &case.old_text);
    case.job("late-job", "queued", json!({"output_dir": plain(&case.old.join("late"))}));
    let error = refused(case.apply(&receipt.receipt.id), "a prepared snapshot must not omit later matching destinations");
    assert!(error.contains("prepared snapshot is stale"), "{error}");
    assert!(case.aliases().aliases.is_empty());
    assert_ne!(case.status(&receipt.receipt.id), "applied");
    assert_eq!(case.field("video_library", "late-library", "root_path"), case.old_text);
    let late: Value = serde_json::from_str(&case.field("job", "late-job", "params_json")).unwrap();
    assert_eq!(late["output_dir"], json!(plain(&case.old.join("late"))));
}

fn apply_rejects_feature_root_created_after_prepare(case: &Case) {
    case.media("identity.mkv", b"identity");
    let receipt = case.prepare(&[]).unwrap();
    case.feature_video_root(&case.old_text);
    let error = refused(case.apply(&receipt.receipt.id), "a new matching feature root invalidates prepare");
    assert!(error.contains("feature video_root now matches"), "{error}");
    assert!(case.aliases().aliases.is_empty());
    assert_eq!(crate::config::load_feature_storage_roots_config(&case.paths).unwrap().video_root, Some(case.old_text.clone()));
}

// --- tampered backups ------------------------------------------------------------------------

fn apply_reopens_and_hashes_alias_backup_before_mutation(case: &Case) {
    case.media("identity.mkv", b"identity");
    let receipt = case.prepare(&[]).expect("prepare with alias backup");
    let backup = &receipt.receipt.backup;
    assert!(backup.aliases_config_verified && !backup.aliases_config_sha256.is_empty());
    let backed_up: RootAliasesConfig = serde_json::from_slice(&fs::read(&backup.aliases_config_path).unwrap()).unwrap();
    assert!(backed_up.aliases.is_empty());
    fs::write(&backup.aliases_config_path, b"{\"schema_version\":1,\"aliases\":[]}").unwrap();
    let error = refused(case.apply(&receipt.receipt.id), "tampered backup must stop before alias activation");
    assert!(error.contains("backup hash changed"), "{error}");
    assert!(case.aliases().aliases.is_empty());
    assert_eq!(case.status(&receipt.receipt.id), "prepared");
}

fn apply_reopens_store_row_backup_before_mutation(case: &Case) {
    case.video_library("lib", &case.old_text);
    case.media("identity.mkv", b"identity");
    let receipt = case.prepare(&[]).expect("prepare with the store row backup");
    let id = receipt.receipt.id.clone();
    let original = fs::read(&receipt.store_backup.rows_path).unwrap();

    // Another well-formed document in its place is refused by its hash.
    let mut document: Value = serde_json::from_slice(&original).unwrap();
    document["rows"][0]["record"]["root_path"] = json!(case.target_text);
    fs::write(&receipt.store_backup.rows_path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    let error = refused(case.apply(&id), "a rewritten row backup must stop before mutation");
    assert!(error.contains("row backup hash changed"), "{error}");
    let error = refused(case.rollback(&id), "a rewritten row backup must stop a rollback too");
    assert!(error.contains("row backup hash changed"), "{error}");

    // A missing backup stops apply; rollback then restores the receipt's recorded originals.
    fs::remove_file(&receipt.store_backup.rows_path).unwrap();
    let error = refused(case.apply(&id), "a missing row backup must stop before mutation");
    assert!(error.contains("row backup is missing"), "{error}");
    assert!(case.aliases().aliases.is_empty());
    assert_eq!(case.status(&id), "prepared");
    assert_eq!(case.field("video_library", "lib", "root_path"), case.old_text);

    fs::write(&receipt.store_backup.rows_path, &original).unwrap();
    assert_eq!(case.apply(&id).unwrap().receipt.status, "applied");
}

fn apply_reopens_feature_config_backup_before_mutation(case: &Case) {
    case.media("identity.mkv", b"identity");
    case.feature_video_root(&case.old_text);
    let receipt = case.prepare(&[]).expect("prepare with feature config backup");
    let backup_path = receipt.receipt.backup.feature_config_path.as_deref().expect("feature config backup path");
    let mut backed_up: FeatureStorageRootsConfig = serde_json::from_slice(&fs::read(backup_path).unwrap()).unwrap();
    backed_up.video_root = Some(case.target_text.clone());
    fs::write(backup_path, serde_json::to_vec_pretty(&backed_up).unwrap()).unwrap();
    let error = refused(case.apply(&receipt.receipt.id), "changed feature config backup must stop before mutation");
    assert!(error.contains("feature config backup"), "{error}");
    assert!(case.aliases().aliases.is_empty());
    assert_eq!(crate::config::load_feature_storage_roots_config(&case.paths).unwrap().video_root, Some(case.old_text.clone()));
    assert_eq!(case.status(&receipt.receipt.id), "prepared");
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0354_root_rebind_refusal_and_recovery_cases_on_the_surrealdb_store() {
    let cli = pinned_server();
    assert!(cli.is_file(), "pinned SurrealDB server missing: {}", cli.display());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile.clone(), root.join("local").join("runtime"), "0.0.0").unwrap();
    let mut runtime = DesktopSurrealRuntime::start_installed_with_migration(
        &profile, &cli,
        || NativeProfileSeed::for_paths(&paths),
        |_, _| Err("a new profile must not run the SQLite migration".into()),
    ).unwrap();
    let cases: [(&str, fn(&Case)); 16] = [
        ("startup_completed_rebind_uses_no_database_admission_or_receipt_publication", startup_completed_rebind_uses_no_store_write_or_receipt_publication),
        ("startup_completed_rebind_requires_every_exact_alias_field_and_current_schema", startup_completed_rebind_requires_every_exact_alias_field_and_current_schema),
        ("startup_completed_rebind_repairs_missing_or_mismatched_alias_with_original_guards", startup_completed_rebind_repairs_missing_or_mismatched_alias_with_original_guards),
        ("queued_destination_dry_run_counts_jobs_not_matching_input_strings", queued_destination_dry_run_counts_jobs_not_matching_input_strings),
        ("apply_and_rollback_refuse_affected_running_jobs_without_partial_publication", apply_and_rollback_refuse_affected_running_jobs_without_partial_publication),
        ("interrupted_rebind_resumes_without_rewriting_historical_library_paths", interrupted_rebind_resume),
        ("identity_evidence_rejects_wrong_same_size_tree", identity_evidence_rejects_wrong_same_size_tree),
        ("identity_evidence_rejects_target_self_attestation_without_readable_old_root", identity_evidence_rejects_target_self_attestation_without_readable_old_root),
        ("identity_evidence_requires_unique_deterministic_bounded_library_coverage", identity_evidence_requires_unique_deterministic_bounded_library_coverage),
        ("rollback_restores_only_receipted_rows_and_preserves_preexisting_destination_rows", rollback_restores_only_receipted_rows_and_preserves_preexisting_destination_rows),
        ("rollback_reconciles_side_effects_that_precede_receipt_updates_and_rechecks_rolled_back_state", rollback_reconciles_side_effects_that_precede_receipt_updates_and_rechecks_rolled_back_state),
        ("apply_rejects_database_rows_created_after_prepare_without_publishing_alias", apply_rejects_database_rows_created_after_prepare_without_publishing_alias),
        ("apply_rejects_feature_root_created_after_prepare", apply_rejects_feature_root_created_after_prepare),
        ("apply_reopens_and_hashes_alias_backup_before_mutation", apply_reopens_and_hashes_alias_backup_before_mutation),
        ("apply_reopens_sqlite_backup_before_mutation (SurrealDB row backup)", apply_reopens_store_row_backup_before_mutation),
        ("apply_reopens_feature_config_backup_before_mutation", apply_reopens_feature_config_backup_before_mutation),
    ];
    let mut failed = Vec::new();
    for (index, (name, run)) in cases.iter().enumerate() {
        let started = std::time::Instant::now();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let case = Case::new(runtime.store(), &root, &format!("case_{index:02}"));
            run(&case);
        }));
        root_rebind::ROOT_REBIND_OPERATION_LOCK.get().map(|lock| lock.clear_poison());
        runtime.store().writes.clear_poison();
        eprintln!("R3 {} {name} ({:?})", if outcome.is_ok() { "PASS" } else { "FAIL" }, started.elapsed());
        if outcome.is_err() {
            failed.push(*name);
        }
    }
    runtime.shutdown().unwrap();
    assert!(failed.is_empty(), "failed root-rebind cases: {failed:?}");
}
