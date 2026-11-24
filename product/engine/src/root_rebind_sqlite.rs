use super::*;
use crate::db;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn count_path_column(conn: &Connection, table: &str, column: &str, from: &str) -> Result<u64> {
    if !table_exists(conn, table)? {
        return Ok(0);
    }
    let sql = format!("SELECT {column} FROM {table} WHERE {column} IS NOT NULL");
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut count = 0;
    for row in rows {
        if descendant_remainder(&row?, from)?.is_some() {
            count += 1;
        }
    }
    Ok(count)
}

fn count_queued_destination_matches(conn: &Connection, from: &str) -> Result<u64> {
    if !table_exists(conn, "job")? {
        return Ok(0);
    }
    let mut statement =
        conn.prepare("SELECT params_json FROM job WHERE status='queued' ORDER BY created_at_ms")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut count = 0;
    for row in rows {
        let mut value: Value = serde_json::from_str(&row?)?;
        if map_queued_destination_fields(&mut value, from, from)? {
            count += 1;
        }
    }
    Ok(count)
}

fn affected_running_destination_job_ids(
    conn: &Connection,
    from: &str,
    to: Option<&str>,
) -> Result<Vec<String>> {
    if !table_exists(conn, "job")? {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(
        "SELECT id, type, params_json FROM job \
         WHERE status='running' ORDER BY created_at_ms,id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut affected = Vec::new();
    for row in rows {
        let (job_id, job_type, params_json) = row?;
        if running_job_affects_rebind(&job_id, &job_type, &params_json, from, to)? {
            record_affected_running_job(&mut affected, job_id)?;
        }
    }
    Ok(affected)
}

fn refuse_affected_running_jobs(
    conn: &Connection,
    from: &str,
    to: Option<&str>,
    operation: &str,
) -> Result<Vec<String>> {
    refuse_if_running_jobs_affected(affected_running_destination_job_ids(conn, from, to)?, operation)
}

pub fn root_rebind_dry_run(paths: &AppPaths, from_root: &str) -> Result<RootRebindDryRun> {
    canonical_root_components(from_root)?;
    let feature_root_matches = feature_root_matches(paths, from_root)?;
    let conn = db::open_readonly(paths)?;
    let running_destination_job_ids = affected_running_destination_job_ids(&conn, from_root, None)?;
    Ok(RootRebindDryRun {
        feature_root_matches,
        video_library_root_matches: count_path_column(
            &conn,
            "video_library",
            "root_path",
            from_root,
        )?,
        youtube_subscription_override_matches: count_path_column(
            &conn,
            "youtube_subscription",
            "output_dir_override",
            from_root,
        )?,
        instagram_subscription_override_matches: count_path_column(
            &conn,
            "instagram_subscription",
            "output_dir_override",
            from_root,
        )?,
        queued_destination_matches: count_queued_destination_matches(&conn, from_root)?,
        running_destination_matches: running_destination_job_ids.len() as u64,
        running_destination_job_ids,
        historical_library_path_matches: count_path_column(
            &conn,
            "library_item",
            "media_path",
            from_root,
        )?,
    })
}

fn canonical_identity_evidence_paths(
    paths: &AppPaths,
    old_root: &Path,
    cancellation: &AtomicBool,
) -> Result<(Vec<(String, PathBuf)>, usize)> {
    let canonical_old_root = canonical_identity_old_root(old_root, cancellation)?;
    let conn = db::open_readonly(paths)?;
    if !table_exists(&conn, "library_item")? {
        return Err(invalid(
            "root rebind has no canonical library metadata from which to select identity evidence",
        ));
    }
    let mut statement = conn.prepare(
        "SELECT media_path FROM library_item WHERE media_path IS NOT NULL AND trim(media_path)<>'' ORDER BY lower(media_path),media_path",
    )?;
    let stored_paths = statement.query_map([], |row| row.get::<_, String>(0))?;
    select_identity_evidence_candidates(
        old_root,
        &canonical_old_root,
        stored_paths.map(|row| row.map_err(EngineError::from)),
        cancellation,
    )
}

fn derive_trusted_identity_evidence(
    paths: &AppPaths,
    old_root: &Path,
    target: &Path,
    requested: &[RootIdentityEvidence],
    cancellation: &AtomicBool,
) -> Result<Vec<RootIdentityEvidence>> {
    if requested.len() > MAX_IDENTITY_EVIDENCE {
        return Err(invalid(format!(
            "root identity evidence must contain at most {MAX_IDENTITY_EVIDENCE} canonical entries"
        )));
    }
    let (selected, _candidate_probe_count) =
        canonical_identity_evidence_paths(paths, old_root, cancellation)?;
    trusted_identity_evidence_from_selection(target, requested, selected, cancellation)
}

fn create_verified_backup(paths: &AppPaths, id: &str) -> Result<RootRebindBackupReference> {
    let backup_dir = paths.root_rebind_backups_dir().join(id);
    std::fs::create_dir_all(&backup_dir)?;
    let sqlite_path = backup_dir.join("app.sqlite");
    if sqlite_path.exists() {
        std::fs::remove_file(&sqlite_path)?;
    }
    let source = db::open_readonly(paths)?;
    let mut destination = Connection::open(&sqlite_path)?;
    {
        let backup = rusqlite::backup::Backup::new(&source, &mut destination)?;
        backup.run_to_completion(256, Duration::from_millis(10), None)?;
    }
    drop(destination);
    let reopened =
        Connection::open_with_flags(&sqlite_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = reopened.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(invalid(format!(
            "SQLite backup integrity failed: {integrity}"
        )));
    }
    let sqlite_sha256 = full_file_sha256(&sqlite_path)?;
    finish_verified_backup(
        paths,
        &backup_dir,
        sqlite_path.to_string_lossy().to_string(),
        integrity,
        sqlite_sha256,
    )
}

fn verify_prepared_backups(receipt: &RootRebindReceipt) -> Result<()> {
    if receipt.backup.sqlite_integrity != "ok"
        || receipt.backup.sqlite_sha256.trim().is_empty()
        || !receipt.backup.feature_config_verified
    {
        return Err(invalid(
            "root rebind backups are not independently verified",
        ));
    }

    let sqlite_path = Path::new(&receipt.backup.sqlite_path);
    if !sqlite_path.is_file() {
        return Err(invalid("root rebind SQLite backup is missing"));
    }
    let reopened =
        Connection::open_with_flags(sqlite_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = reopened.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(invalid(format!(
            "root rebind SQLite backup integrity changed after prepare: {integrity}"
        )));
    }
    if full_file_sha256(sqlite_path)? != receipt.backup.sqlite_sha256 {
        return Err(invalid(
            "root rebind SQLite backup hash changed after prepare",
        ));
    }
    verify_feature_and_alias_backups(receipt)
}

fn collect_path_changes(
    conn: &Connection,
    surface: &str,
    table: &str,
    id_column: &str,
    path_column: &str,
    from: &str,
    to: &str,
) -> Result<Vec<RootRebindRowChange>> {
    if !table_exists(conn, table)? {
        return Ok(Vec::new());
    }
    let query =
        format!("SELECT {id_column}, {path_column} FROM {table} WHERE {path_column} IS NOT NULL");
    let mut statement = conn.prepare(&query)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut changes = Vec::new();
    for (row_id, original_value) in rows {
        if let Some(change) = path_rebind_change(surface, row_id, path_column, original_value, from, to)? {
            changes.push(change);
        }
    }
    Ok(changes)
}

fn collect_queued_destination_changes(
    conn: &Connection,
    from: &str,
    to: &str,
) -> Result<Vec<RootRebindRowChange>> {
    if !table_exists(conn, "job")? {
        return Ok(Vec::new());
    }
    let mut statement = conn
        .prepare("SELECT id, params_json FROM job WHERE status='queued' ORDER BY created_at_ms")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut changes = Vec::new();
    for (row_id, original_value) in rows {
        if let Some(change) = queued_destination_change(row_id, original_value, from, to)? {
            changes.push(change);
        }
    }
    Ok(changes)
}

fn collect_database_rebind_changes(
    conn: &Connection,
    from: &str,
    to: &str,
) -> Result<Vec<RootRebindRowChange>> {
    let mut changes = Vec::new();
    changes.extend(collect_path_changes(
        conn,
        "video_library",
        "video_library",
        "id",
        "root_path",
        from,
        to,
    )?);
    changes.extend(collect_path_changes(
        conn,
        "youtube_subscription",
        "youtube_subscription",
        "id",
        "output_dir_override",
        from,
        to,
    )?);
    changes.extend(collect_path_changes(
        conn,
        "instagram_subscription",
        "instagram_subscription",
        "id",
        "output_dir_override",
        from,
        to,
    )?);
    changes.extend(collect_queued_destination_changes(conn, from, to)?);
    changes.sort_by(|left, right| {
        (&left.surface, &left.row_id, &left.field).cmp(&(
            &right.surface,
            &right.row_id,
            &right.field,
        ))
    });
    Ok(changes)
}

fn reject_unrecorded_database_matches(
    conn: &Connection,
    receipt: &RootRebindReceipt,
) -> Result<()> {
    reject_unrecorded_changes(
        receipt,
        collect_database_rebind_changes(conn, &receipt.from_root, &receipt.to_root)?,
    )
}

fn collect_rebind_changes(
    paths: &AppPaths,
    from: &str,
    to: &str,
) -> Result<Vec<RootRebindRowChange>> {
    let conn = db::open_readonly(paths)?;
    let mut changes = collect_database_rebind_changes(&conn, from, to)?;
    changes.extend(feature_root_rebind_change(paths, from, to)?);
    changes.sort_by(|left, right| {
        (&left.surface, &left.row_id, &left.field).cmp(&(
            &right.surface,
            &right.row_id,
            &right.field,
        ))
    });
    Ok(changes)
}

pub fn prepare_root_rebind(
    paths: &AppPaths,
    from_root: &str,
    to_root: &Path,
    evidence: &[RootIdentityEvidence],
) -> Result<RootRebindReceipt> {
    let cancellation = AtomicBool::new(false);
    prepare_root_rebind_cancellable(paths, from_root, to_root, evidence, &cancellation)
}

pub fn prepare_root_rebind_cancellable(
    paths: &AppPaths,
    from_root: &str,
    to_root: &Path,
    evidence: &[RootIdentityEvidence],
    cancellation: &AtomicBool,
) -> Result<RootRebindReceipt> {
    canonical_root_components(from_root)?;
    let to_root_text = to_root.to_string_lossy().to_string();
    canonical_root_components(&to_root_text)?;
    {
        let conn = db::open_readonly(paths)?;
        refuse_affected_running_jobs(&conn, from_root, Some(&to_root_text), "prepare")?;
    }
    validate_proposed_root_alias(paths, from_root, to_root)?;
    probe_rebind_roots(from_root, to_root, cancellation)?;
    let verified_evidence = derive_trusted_identity_evidence(
        paths,
        Path::new(from_root),
        to_root,
        evidence,
        cancellation,
    )?;
    let id = format!("root-rebind-{}", Uuid::new_v4());
    let affected_rows = collect_rebind_changes(paths, from_root, &to_root_text)?;
    let backup = create_verified_backup(paths, &id)?;
    let dry_run = root_rebind_dry_run(paths, from_root)?;
    let now = now_ms();
    let receipt = RootRebindReceipt {
        schema_version: ROOT_REBIND_RECEIPT_SCHEMA_VERSION,
        id,
        from_root: from_root.to_string(),
        to_root: to_root_text,
        target_verified_at_ms: now,
        status: "prepared".to_string(),
        phase: "backups_verified".to_string(),
        identity_evidence: verified_evidence,
        dry_run,
        backup,
        affected_rows,
        created_at_ms: now,
        updated_at_ms: now,
    };
    if let Err(error) = write_receipt(paths, &receipt) {
        let backup_dir = paths.root_rebind_backups_dir().join(&receipt.id);
        return match std::fs::remove_dir_all(&backup_dir) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(invalid(format!(
                "root rebind receipt persistence failed ({error}); orphan backup cleanup also failed at {} ({cleanup_error})",
                backup_dir.to_string_lossy()
            ))),
        };
    }
    Ok(receipt)
}

fn apply_recorded_database_changes(
    tx: &rusqlite::Transaction<'_>,
    changes: &[RootRebindRowChange],
    forward: bool,
) -> Result<()> {
    for change in changes
        .iter()
        .filter(|change| change.surface != "feature_storage_roots")
    {
        let (table, id_column, field) = match (change.surface.as_str(), change.field.as_str()) {
            ("video_library", "root_path") => ("video_library", "id", "root_path"),
            ("youtube_subscription", "output_dir_override") => {
                ("youtube_subscription", "id", "output_dir_override")
            }
            ("instagram_subscription", "output_dir_override") => {
                ("instagram_subscription", "id", "output_dir_override")
            }
            ("job", "params_json") => ("job", "id", "params_json"),
            _ => {
                return Err(invalid(
                    "root rebind receipt contains an unsupported database surface",
                ))
            }
        };
        let (expected, replacement) = if forward {
            (&change.original_value, &change.rebound_value)
        } else {
            (&change.rebound_value, &change.original_value)
        };
        let query = format!("SELECT {field} FROM {table} WHERE {id_column}=?1");
        let current = tx
            .query_row(&query, [&change.row_id], |row| row.get::<_, String>(0))
            .optional()?;
        match current.as_deref() {
            Some(value) if value == replacement => continue,
            Some(value) if value == expected => {
                let update =
                    format!("UPDATE {table} SET {field}=?1 WHERE {id_column}=?2 AND {field}=?3");
                if tx.execute(&update, params![replacement, change.row_id, expected])? != 1 {
                    return Err(invalid(format!(
                        "root rebind row changed concurrently: {}:{}",
                        change.surface, change.row_id
                    )));
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "root rebind refused to overwrite a changed row: {}:{}",
                    change.surface, change.row_id
                )))
            }
            None => {
                return Err(invalid(format!(
                    "root rebind receipt row is missing: {}:{}",
                    change.surface, change.row_id
                )))
            }
        }
    }
    Ok(())
}

fn verify_recorded_database_state(
    paths: &AppPaths,
    changes: &[RootRebindRowChange],
    forward: bool,
) -> Result<()> {
    let conn = db::open_readonly(paths)?;
    for change in changes
        .iter()
        .filter(|change| change.surface != "feature_storage_roots")
    {
        let (table, id_column, field) = match (change.surface.as_str(), change.field.as_str()) {
            ("video_library", "root_path") => ("video_library", "id", "root_path"),
            ("youtube_subscription", "output_dir_override") => {
                ("youtube_subscription", "id", "output_dir_override")
            }
            ("instagram_subscription", "output_dir_override") => {
                ("instagram_subscription", "id", "output_dir_override")
            }
            ("job", "params_json") => ("job", "id", "params_json"),
            _ => {
                return Err(invalid(
                    "root rebind receipt contains an unsupported database surface",
                ))
            }
        };
        let expected = if forward {
            &change.rebound_value
        } else {
            &change.original_value
        };
        let query = format!("SELECT {field} FROM {table} WHERE {id_column}=?1");
        let current = conn
            .query_row(&query, [&change.row_id], |row| row.get::<_, String>(0))
            .optional()?;
        if current.as_deref() != Some(expected.as_str()) {
            return Err(invalid(format!(
                "root rebind state verification failed for {}:{}",
                change.surface, change.row_id
            )));
        }
    }
    Ok(())
}

pub fn apply_prepared_root_rebind(
    paths: &AppPaths,
    receipt_id: &str,
    stop_after: Option<RootRebindStopAfter>,
) -> Result<RootRebindReceipt> {
    let cancellation = AtomicBool::new(false);
    apply_prepared_root_rebind_cancellable(paths, receipt_id, stop_after, &cancellation)
}

pub fn apply_prepared_root_rebind_cancellable(
    paths: &AppPaths,
    receipt_id: &str,
    stop_after: Option<RootRebindStopAfter>,
    cancellation: &AtomicBool,
) -> Result<RootRebindReceipt> {
    let _operation_guard = ROOT_REBIND_OPERATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| invalid("root rebind operation lock is poisoned"))?;
    let mut receipt = root_rebind_receipt_status(paths, receipt_id)?;
    if receipt.schema_version != ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
        return Err(invalid(
            "root rebind receipt schema is stale; prepare a new dry run before applying",
        ));
    }
    if !matches!(receipt.status.as_str(), "prepared" | "applying" | "applied") {
        return Err(invalid("root rebind receipt is not applicable"));
    }
    {
        let conn = db::open_readonly(paths)?;
        refuse_affected_running_jobs(&conn, &receipt.from_root, Some(&receipt.to_root), "apply")?;
    }
    let target = PathBuf::from(&receipt.to_root);
    verify_identity_evidence(&target, &receipt.identity_evidence, cancellation)?;
    if cancellation.load(Ordering::Relaxed) {
        return Err(invalid("root rebind canceled before mutation"));
    }
    verify_prepared_backups(&receipt)?;
    reject_unrecorded_feature_match(paths, &receipt)?;
    receipt.status = "applying".to_string();
    receipt.updated_at_ms = now_ms();
    write_receipt(paths, &receipt)?;

    if receipt.phase == "backups_verified" {
        receipt.phase = "database_applying".to_string();
        receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
    }
    if receipt.phase == "database_applying" {
        let mut conn = db::write_context(paths)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_affected_running_jobs(&tx, &receipt.from_root, Some(&receipt.to_root), "apply")?;
        reject_unrecorded_database_matches(&tx, &receipt)?;
        apply_recorded_database_changes(&tx, &receipt.affected_rows, true)?;
        tx.commit()?;
        verify_recorded_database_state(paths, &receipt.affected_rows, true)?;
        receipt.phase = "database_applied".to_string();
        receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
    }
    if receipt.phase == "database_applied" && stop_after == Some(RootRebindStopAfter::Database) {
        return Ok(receipt);
    }

    if receipt.phase == "database_applied" {
        receipt.phase = "feature_config_applying".to_string();
        receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
    }
    if receipt.phase == "feature_config_applying" {
        // Reserve the job database while checking the running set and publishing the
        // feature-root change. A runner cannot transition a newly claimed job to running
        // between this check and the config write.
        let mut conn = db::write_context(paths)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_affected_running_jobs(&tx, &receipt.from_root, Some(&receipt.to_root), "apply")?;
        reject_unrecorded_feature_match(paths, &receipt)?;
        apply_recorded_feature_change(paths, &receipt.affected_rows, true)?;
        verify_recorded_feature_state(paths, &receipt.affected_rows, true)?;
        tx.commit()?;
        receipt.phase = "feature_config_applied".to_string();
        receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
    }
    if receipt.phase == "feature_config_applied"
        && stop_after == Some(RootRebindStopAfter::FeatureConfig)
    {
        return Ok(receipt);
    }

    if receipt.phase == "feature_config_applied" {
        receipt.phase = "alias_activating".to_string();
        receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
    }
    if receipt.phase == "alias_activating" || receipt.phase == "alias_activated" {
        // Hold a SQLite write reservation from the last stale-snapshot check through alias and
        // receipt publication. Rows created after prepare cannot slip into the old-root gap
        // between validation and the externally visible applied state.
        let mut conn = db::write_context(paths)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_affected_running_jobs(&tx, &receipt.from_root, Some(&receipt.to_root), "apply")?;
        reject_unrecorded_database_matches(&tx, &receipt)?;
        config::with_feature_storage_roots_config_lock(paths, |feature_config| {
            reject_unrecorded_feature_match_config(feature_config, &receipt)?;
            activate_receipt_alias(paths, &receipt)?;
            receipt.phase = "alias_activated".to_string();
            receipt.status = "applied".to_string();
            receipt.updated_at_ms = now_ms();
            write_receipt(paths, &receipt)?;
            Ok(())
        })?;
        tx.commit()?;
    }
    Ok(receipt)
}

pub fn rollback_root_rebind(paths: &AppPaths, receipt_id: &str) -> Result<RootRebindReceipt> {
    let _operation_guard = ROOT_REBIND_OPERATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| invalid("root rebind operation lock is poisoned"))?;
    let mut receipt = root_rebind_receipt_status(paths, receipt_id)?;
    if receipt.schema_version != ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
        return Err(invalid(
            "root rebind receipt schema is stale; automatic rollback is unsafe",
        ));
    }
    if !matches!(
        receipt.status.as_str(),
        "prepared" | "applying" | "applied" | "rolling_back" | "rolled_back"
    ) {
        return Err(invalid("root rebind receipt is not rollback-capable"));
    }
    {
        let conn = db::open_readonly(paths)?;
        refuse_affected_running_jobs(
            &conn,
            &receipt.from_root,
            Some(&receipt.to_root),
            "rollback",
        )?;
    }

    // Persist rollback intent before touching either store. Every side effect below is
    // idempotent and reconciles actual values, never the possibly stale receipt phase.
    receipt.status = "rolling_back".to_string();
    receipt.phase = "rolling_back".to_string();
    receipt.updated_at_ms = now_ms();
    write_receipt(paths, &receipt)?;

    {
        let mut conn = db::write_context(paths)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_affected_running_jobs(&tx, &receipt.from_root, Some(&receipt.to_root), "rollback")?;
        apply_recorded_database_changes(&tx, &receipt.affected_rows, false)?;
        tx.commit()?;
    }
    verify_recorded_database_state(paths, &receipt.affected_rows, false)?;

    // A second immediate reservation spans the non-database rollback surfaces. If a
    // runner claimed a job after the database rollback committed, this check refuses the
    // continuation; otherwise no job can become running until feature config and aliases
    // both point back to the old root.
    {
        let mut conn = db::write_context(paths)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_affected_running_jobs(&tx, &receipt.from_root, Some(&receipt.to_root), "rollback")?;
        apply_recorded_feature_change(paths, &receipt.affected_rows, false)?;
        verify_recorded_feature_state(paths, &receipt.affected_rows, false)?;

        remove_receipt_alias(paths, &receipt.id)?;
        tx.commit()?;
    }
    receipt.status = "rolled_back".to_string();
    receipt.phase = "rolled_back".to_string();
    receipt.updated_at_ms = now_ms();
    write_receipt(paths, &receipt)?;
    Ok(receipt)
}

/// Resume incomplete operations and repair missing aliases. Completed matching receipts
/// require neither database admission nor another publication of their durable receipt.
/// A merely prepared receipt remains inert and requires an explicit guarded apply call.
pub fn reconcile_incomplete_root_rebinds(paths: &AppPaths) -> Result<Vec<RootRebindReceipt>> {
    let mut reconciled = Vec::new();
    for receipt in list_root_rebind_receipts(paths)? {
        if receipt.status == "applying" {
            reconciled.push(apply_prepared_root_rebind(paths, &receipt.id, None)?);
        } else if receipt.status == "applied" {
            if let Some(completed) = completed_rebind_with_matching_alias(paths, &receipt)? {
                reconciled.push(completed);
            } else {
                reconciled.push(apply_prepared_root_rebind(paths, &receipt.id, None)?);
            }
        } else if receipt.status == "rolling_back" {
            reconciled.push(rollback_root_rebind(paths, &receipt.id)?);
        }
    }
    Ok(reconciled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, paths::AppPaths};
    use super::super::tests::alias;

    fn requested_evidence(relative_path: &str) -> RootIdentityEvidence {
        RootIdentityEvidence {
            relative_path: relative_path.to_string(),
            expected_bytes: None,
            observed_bytes: 0,
            expected_sample_sha256: None,
            observed_sample_sha256: String::new(),
        }
    }

    fn completed_startup_rebind_fixture() -> (tempfile::TempDir, AppPaths, RootRebindReceipt) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old.join("identity.mp4"), b"identity").unwrap();
        std::fs::write(target.join("identity.mp4"), b"identity").unwrap();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO video_library(id,name,root_path,active,kind,created_at_ms,updated_at_ms)
             VALUES('lib','Library',?1,1,'custom',1,1)",
            [old.to_string_lossy().to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path)
             VALUES('item',1,'file','file://identity','Identity',?1)",
            [old.join("identity.mp4").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(
            &paths,
            &old.to_string_lossy(),
            &target,
            &[requested_evidence("identity.mp4")],
        )
        .unwrap();
        let applied = apply_prepared_root_rebind(&paths, &receipt.id, None).unwrap();
        assert_eq!(applied.status, "applied");
        assert_eq!(applied.phase, "alias_activated");
        (dir, paths, applied)
    }

    #[test]
    fn startup_completed_rebind_uses_no_database_admission_or_receipt_publication() {
        let (_dir, paths, receipt) = completed_startup_rebind_fixture();
        let receipt_path = validated_receipt_path(&paths, &receipt.id).unwrap();
        let receipt_before = std::fs::read(&receipt_path).unwrap();
        let alias_before = std::fs::read(paths.root_aliases_config_path()).unwrap();
        let database = db::AppDatabase::for_paths(&paths).unwrap();
        // Closing all admission makes even an attempted read/write fail immediately.
        database.shutdown_and_drain(Duration::from_secs(1)).unwrap();
        let operations_before = database.snapshot().recent_receipts.len();

        let reconciled = reconcile_incomplete_root_rebinds(&paths).unwrap();
        assert_eq!(reconciled.len(), 1);
        assert_eq!(reconciled[0].id, receipt.id);
        assert_eq!(reconciled[0].status, "applied");
        assert_eq!(database.snapshot().recent_receipts.len(), operations_before);
        assert_eq!(std::fs::read(&receipt_path).unwrap(), receipt_before);
        assert_eq!(std::fs::read(paths.root_aliases_config_path()).unwrap(), alias_before);
    }

    #[test]
    fn startup_completed_rebind_requires_every_exact_alias_field_and_current_schema() {
        let (_dir, paths, receipt) = completed_startup_rebind_fixture();
        let aliases = load_root_aliases(&paths).unwrap();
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
            save_root_aliases(&paths, &config).unwrap();
            assert!(completed_rebind_with_matching_alias(&paths, &receipt)
                .unwrap()
                .is_none(), "mismatched alias must recover: {changed:?}");
        }
        let mut config = aliases.clone();
        config.schema_version += 1;
        save_root_aliases(&paths, &config).unwrap();
        assert!(completed_rebind_with_matching_alias(&paths, &receipt).unwrap().is_none());
        let mut duplicate = expected;
        duplicate.status = "inactive".to_string();
        let mut config = aliases.clone();
        config.aliases.push(duplicate);
        save_root_aliases(&paths, &config).unwrap();
        assert!(completed_rebind_with_matching_alias(&paths, &receipt).unwrap().is_none());
        save_root_aliases(&paths, &aliases).unwrap();

        for field in ["schema", "phase", "status"] {
            let mut changed = receipt.clone();
            match field {
                "schema" => changed.schema_version -= 1,
                "phase" => changed.phase = "alias_activating".to_string(),
                _ => changed.status = "applying".to_string(),
            }
            assert!(completed_rebind_with_matching_alias(&paths, &changed).unwrap().is_none());
        }
        // The inventory can be stale while rollback changes the durable receipt.
        let mut rolling_back = receipt.clone();
        rolling_back.status = "rolling_back".to_string();
        write_receipt(&paths, &rolling_back).unwrap();
        assert!(completed_rebind_with_matching_alias(&paths, &receipt).unwrap().is_none());
    }

    #[test]
    fn startup_completed_rebind_repairs_missing_or_mismatched_alias_with_original_guards() {
        let (_dir, paths, receipt) = completed_startup_rebind_fixture();
        let aliases = load_root_aliases(&paths).unwrap();
        for missing in [true, false] {
            let mut config = aliases.clone();
            if missing {
                config.aliases.clear();
            } else {
                config.aliases[0].receipt_path.push_str("-stale");
            }
            save_root_aliases(&paths, &config).unwrap();
            assert!(completed_rebind_with_matching_alias(&paths, &receipt).unwrap().is_none());
            let reconciled = reconcile_incomplete_root_rebinds(&paths).unwrap();
            assert_eq!(reconciled.len(), 1);
            assert_eq!(reconciled[0].status, "applied");
            assert_eq!(load_root_aliases(&paths).unwrap(), aliases);
        }
        let conn = db::open_readonly(&paths).unwrap();
        let historical: String = conn.query_row(
            "SELECT media_path FROM library_item WHERE id='item'", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(historical, Path::new(&receipt.from_root).join("identity.mp4").to_string_lossy());
    }

    #[test]
    fn queued_destination_dry_run_counts_jobs_not_matching_input_strings() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        let insert = |id: &str, status: &str, params_json: Value| {
            conn.execute(
                "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES(?1,'download_direct_url',?2,0,?3,1,'log')",
                params![id, status, serde_json::to_string(&params_json).unwrap()],
            )
            .unwrap();
        };
        insert(
            "destination-match",
            "queued",
            serde_json::json!({
                "output_dir": r"C:\old\downloads",
                "path": r"C:\old\input.mp4"
            }),
        );
        insert(
            "input-only",
            "queued",
            serde_json::json!({
                "output_dir": r"E:\other",
                "path": r"C:\old\input.mp4",
                "pipeline": { "source_path": r"C:\old\nested.mp4" }
            }),
        );
        insert(
            "not-queued",
            "running",
            serde_json::json!({ "output_dir": r"C:\old\downloads" }),
        );
        drop(conn);

        let dry_run = root_rebind_dry_run(&paths, r"C:\old").unwrap();
        assert_eq!(dry_run.queued_destination_matches, 1);
        assert_eq!(dry_run.running_destination_matches, 1);
        assert_eq!(
            dry_run.running_destination_job_ids,
            vec!["not-queued".to_string()]
        );
    }

    #[test]
    fn apply_and_rollback_refuse_affected_running_jobs_without_partial_publication() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        drop(conn);
        let old_root = dir.path().join("old");
        let target_root = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target_root).unwrap();
        std::fs::write(old_root.join("identity.bin"), b"same").unwrap();
        std::fs::write(target_root.join("identity.bin"), b"same").unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let target_root_text = target_root.to_string_lossy().to_string();
        db::write_context(&paths)
            .unwrap()
            .execute(
                "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('root-rebind-identity',1,'local_file','file://identity','Identity',?1)",
                [old_root.join("identity.bin").to_string_lossy().as_ref()],
            )
            .unwrap();
        let receipt = prepare_root_rebind(
            &paths,
            &old_root_text,
            &target_root,
            &[requested_evidence("identity.bin")],
        )
        .unwrap();

        let insert_running = |id: &str, output_dir: &str| {
            let conn = db::write_context(&paths).unwrap();
            conn.execute(
                "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES(?1,'download_direct_url','running',0,?2,1,'log')",
                params![
                    id,
                    serde_json::to_string(&serde_json::json!({ "output_dir": output_dir }))
                        .unwrap()
                ],
            )
            .unwrap();
        };
        let finish = |id: &str| {
            db::write_context(&paths)
                .unwrap()
                .execute("UPDATE job SET status='succeeded' WHERE id=?1", [id])
                .unwrap();
        };

        insert_running("running-before-apply", &old_root_text);
        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("apply must refuse an affected in-flight writer");
        assert!(
            error.to_string().contains("running-before-apply"),
            "{error}"
        );
        assert!(load_root_aliases(&paths)
            .unwrap()
            .aliases
            .iter()
            .all(|alias| alias.id != receipt.id));
        assert_eq!(
            root_rebind_receipt_status(&paths, &receipt.id)
                .unwrap()
                .status,
            "prepared"
        );

        finish("running-before-apply");
        let applied = apply_prepared_root_rebind(&paths, &receipt.id, None).unwrap();
        assert_eq!(applied.status, "applied");

        insert_running("running-before-rollback", &target_root_text);
        let error = rollback_root_rebind(&paths, &receipt.id)
            .expect_err("rollback must refuse an affected in-flight writer");
        assert!(
            error.to_string().contains("running-before-rollback"),
            "{error}"
        );
        assert!(load_root_aliases(&paths)
            .unwrap()
            .aliases
            .iter()
            .any(|alias| alias.id == receipt.id && alias.status == "active"));
        assert_eq!(
            root_rebind_receipt_status(&paths, &receipt.id)
                .unwrap()
                .status,
            "applied"
        );

        finish("running-before-rollback");
        let rolled_back = rollback_root_rebind(&paths, &receipt.id).unwrap();
        assert_eq!(rolled_back.status, "rolled_back");
    }

    #[test]
    fn interrupted_rebind_resumes_without_rewriting_historical_library_paths() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        std::fs::create_dir_all(&old_root).unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let legacy_path = old_root.join("legacy.mp4").to_string_lossy().to_string();
        std::fs::write(old_root.join("legacy.mp4"), b"identity").unwrap();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO video_library(id,name,root_path,active,kind,created_at_ms,updated_at_ms) VALUES('lib','Library',?1,1,'custom',1,1)",
            [&old_root_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('item',1,'file','file://legacy','Legacy',?1)",
            [&legacy_path],
        )
        .unwrap();
        drop(conn);
        config::save_feature_storage_roots_config(
            &paths,
            &FeatureStorageRootsConfig {
                video_root: Some(old_root_text.clone()),
                ..FeatureStorageRootsConfig::default()
            },
        )
        .unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("legacy.mp4"), b"identity").unwrap();
        let receipt = prepare_root_rebind(
            &paths,
            &old_root_text,
            &target,
            &[requested_evidence("legacy.mp4")],
        )
        .unwrap();
        // Crash failpoint: the DB commit happened after durable intent but before the phase
        // completion receipt. Resume must inspect/idempotently accept that actual state.
        let mut crash_receipt = receipt.clone();
        crash_receipt.status = "applying".to_string();
        crash_receipt.phase = "database_applying".to_string();
        write_receipt(&paths, &crash_receipt).unwrap();
        let mut conn = db::write_context(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        apply_recorded_database_changes(&tx, &receipt.affected_rows, true).unwrap();
        tx.commit().unwrap();
        drop(conn);
        let partial =
            apply_prepared_root_rebind(&paths, &receipt.id, Some(RootRebindStopAfter::Database))
                .unwrap();
        assert_eq!(partial.phase, "database_applied");

        // Second crash failpoint: config was atomically written, but its phase receipt was not.
        let mut config_crash_receipt = partial.clone();
        config_crash_receipt.status = "applying".to_string();
        config_crash_receipt.phase = "feature_config_applying".to_string();
        write_receipt(&paths, &config_crash_receipt).unwrap();
        apply_recorded_feature_change(&paths, &receipt.affected_rows, true).unwrap();
        let reconciled = reconcile_incomplete_root_rebinds(&paths).unwrap();
        assert_eq!(reconciled.len(), 1);
        let done = reconciled.into_iter().next().unwrap();
        assert_eq!(done.status, "applied");
        let conn = db::open_readonly(&paths).unwrap();
        let media_path: String = conn
            .query_row(
                "SELECT media_path FROM library_item WHERE id='item'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(media_path, legacy_path);

        let rolled_back = rollback_root_rebind(&paths, &receipt.id).unwrap();
        assert_eq!(rolled_back.status, "rolled_back");
        let rolled_back_again = rollback_root_rebind(&paths, &receipt.id).unwrap();
        assert_eq!(rolled_back_again.status, "rolled_back");
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        let conn = db::open_readonly(&paths).unwrap();
        let library_root: String = conn
            .query_row(
                "SELECT root_path FROM video_library WHERE id='lib'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(library_root, old_root_text);
    }

    #[test]
    fn identity_evidence_rejects_wrong_same_size_tree() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.bin"), b"expected").unwrap();
        std::fs::write(target.join("identity.bin"), b"wrongone").unwrap();
        let conn = db::write_context(&paths).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity-item',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.bin").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let error = prepare_root_rebind(
            &paths,
            &old_root.to_string_lossy(),
            &target,
            &[requested_evidence("identity.bin")],
        )
        .expect_err("same-size wrong content must not prove root identity");
        assert!(error.to_string().contains("sampled content mismatch"));
    }

    #[test]
    fn identity_evidence_rejects_target_self_attestation_without_readable_old_root() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let missing_old = dir.path().join("missing-old-root");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("identity.bin"), b"identity").unwrap();
        let target_hash = sampled_content_sha256(&target.join("identity.bin")).unwrap();
        let error = prepare_root_rebind(
            &paths,
            &missing_old.to_string_lossy(),
            &target,
            &[RootIdentityEvidence {
                expected_sample_sha256: Some(target_hash.clone()),
                observed_sample_sha256: target_hash,
                ..requested_evidence("identity.bin")
            }],
        )
        .expect_err("target self-attestation must not replace canonical old-root evidence");
        assert!(error.to_string().contains("old root is unavailable"));
    }

    #[test]
    fn identity_evidence_requires_unique_deterministic_bounded_library_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let conn = db::write_context(&paths).unwrap();
        for (index, name) in ["a.mp4", "b.mp4", "c.mp4", "d.mp4"].iter().enumerate() {
            let bytes = format!("canonical-{name}");
            std::fs::write(old_root.join(name), &bytes).unwrap();
            std::fs::write(target.join(name), &bytes).unwrap();
            conn.execute(
                "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'local_file',?2,?3,?4)",
                params![
                    format!("item-{index}"),
                    format!("file://{name}"),
                    *name,
                    old_root.join(name).to_string_lossy().to_string()
                ],
            )
            .unwrap();
        }
        drop(conn);

        let arbitrary = prepare_root_rebind(
            &paths,
            &old_root.to_string_lossy(),
            &target,
            &[requested_evidence("b.mp4")],
        )
        .expect_err("one caller-selected file cannot replace deterministic coverage");
        assert!(arbitrary.to_string().contains("exactly cover"));

        let repeated = prepare_root_rebind(
            &paths,
            &old_root.to_string_lossy(),
            &target,
            &[
                requested_evidence("a.mp4"),
                requested_evidence("a.mp4"),
                requested_evidence("d.mp4"),
            ],
        )
        .expect_err("repeated evidence must be refused");
        assert!(repeated.to_string().contains("repeated canonical path"));

        let receipt = prepare_root_rebind(&paths, &old_root.to_string_lossy(), &target, &[])
            .expect("engine-selected first/middle/last canonical coverage");
        assert_eq!(
            receipt
                .identity_evidence
                .iter()
                .map(|entry| entry.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec!["a.mp4", "c.mp4", "d.mp4"]
        );
    }

    #[test]
    fn rollback_restores_only_receipted_rows_and_preserves_preexisting_destination_rows() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.bin"), b"identity").unwrap();
        std::fs::write(target.join("identity.bin"), b"identity").unwrap();
        let old_downloads = old_root.join("downloads").to_string_lossy().to_string();
        let old_source = old_root.join("source.mp4").to_string_lossy().to_string();
        let old_untouched = old_root
            .join("must-not-be-rewritten.mp4")
            .to_string_lossy()
            .to_string();
        let moved_destination = target.join("downloads").to_string_lossy().to_string();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity-item',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.bin").to_string_lossy().to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES('move-me','download_direct_url','queued',0,?1,1,'move.log')",
            [serde_json::json!({"output_dir": old_downloads, "input_path": old_source}).to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES('already-there','download_direct_url','queued',0,?1,1,'existing.log')",
            [serde_json::json!({"output_dir": moved_destination, "input_path": old_untouched}).to_string()],
        ).unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(
            &paths,
            &old_root.to_string_lossy(),
            &target,
            &[requested_evidence("identity.bin")],
        )
        .unwrap();
        assert!(receipt
            .affected_rows
            .iter()
            .any(|row| row.row_id == "move-me"));
        assert!(!receipt
            .affected_rows
            .iter()
            .any(|row| row.row_id == "already-there"));
        apply_prepared_root_rebind(&paths, &receipt.id, None).unwrap();
        rollback_root_rebind(&paths, &receipt.id).unwrap();
        let conn = db::open_readonly(&paths).unwrap();
        let moved: String = conn
            .query_row(
                "SELECT params_json FROM job WHERE id='move-me'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let existing: String = conn
            .query_row(
                "SELECT params_json FROM job WHERE id='already-there'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let moved: serde_json::Value = serde_json::from_str(&moved).unwrap();
        let existing: serde_json::Value = serde_json::from_str(&existing).unwrap();
        assert_eq!(
            moved["output_dir"],
            old_root.join("downloads").to_string_lossy().as_ref()
        );
        assert_eq!(
            moved["input_path"],
            old_root.join("source.mp4").to_string_lossy().as_ref()
        );
        assert_eq!(
            existing["output_dir"],
            target.join("downloads").to_string_lossy().as_ref()
        );
        assert_eq!(
            existing["input_path"],
            old_root
                .join("must-not-be-rewritten.mp4")
                .to_string_lossy()
                .as_ref()
        );
    }

    #[test]
    fn rollback_reconciles_side_effects_that_precede_receipt_updates_and_rechecks_rolled_back_state(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("canonical.mp4"), b"canonical-media").unwrap();
        std::fs::write(target.join("canonical.mp4"), b"canonical-media").unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let target_text = target.to_string_lossy().to_string();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO video_library(id,name,root_path,active,kind,created_at_ms,updated_at_ms) VALUES('lib','Library',?1,1,'custom',1,1)",
            [&old_root_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('canonical-item',1,'local_file','file://canonical','Canonical',?1)",
            [old_root.join("canonical.mp4").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        config::save_feature_storage_roots_config(
            &paths,
            &FeatureStorageRootsConfig {
                video_root: Some(old_root_text.clone()),
                ..FeatureStorageRootsConfig::default()
            },
        )
        .unwrap();

        let receipt = prepare_root_rebind(
            &paths,
            &old_root_text,
            &target,
            &[requested_evidence("canonical.mp4")],
        )
        .unwrap();

        // Deterministic crash failpoint: every side effect has committed, while the durable
        // receipt still describes only the pre-side-effect state.
        let mut conn = db::write_context(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        apply_recorded_database_changes(&tx, &receipt.affected_rows, true).unwrap();
        tx.commit().unwrap();
        drop(conn);
        apply_recorded_feature_change(&paths, &receipt.affected_rows, true).unwrap();
        let mut aliases = load_root_aliases(&paths).unwrap();
        aliases
            .aliases
            .push(alias(&receipt.id, &old_root_text, &target_text));
        save_root_aliases(&paths, &aliases).unwrap();

        let rolled_back = rollback_root_rebind(&paths, &receipt.id).unwrap();
        assert_eq!(rolled_back.status, "rolled_back");
        verify_recorded_database_state(&paths, &receipt.affected_rows, false).unwrap();
        verify_recorded_feature_state(&paths, &receipt.affected_rows, false).unwrap();
        assert!(load_root_aliases(&paths)
            .unwrap()
            .aliases
            .iter()
            .all(|entry| entry.id != receipt.id));

        // A stale external rebound after the receipt said rolled_back must be repaired; the old
        // early-return behavior would have left state rebound while claiming rollback success.
        let mut conn = db::write_context(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        apply_recorded_database_changes(&tx, &receipt.affected_rows, true).unwrap();
        tx.commit().unwrap();
        drop(conn);
        let rolled_back_again = rollback_root_rebind(&paths, &receipt.id).unwrap();
        assert_eq!(rolled_back_again.status, "rolled_back");
        verify_recorded_database_state(&paths, &receipt.affected_rows, false).unwrap();
    }

    #[test]
    fn apply_rejects_database_rows_created_after_prepare_without_publishing_alias() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.mkv"), b"identity").unwrap();
        std::fs::write(target.join("identity.mkv"), b"identity").unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.mkv").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(&paths, &old_root_text, &target, &[]).unwrap();

        let conn = db::write_context(&paths).unwrap();
        conn.execute(
            "INSERT INTO video_library(id,name,root_path,active,kind,created_at_ms,updated_at_ms) VALUES('late-library','Late',?1,1,'custom',1,1)",
            [&old_root_text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES('late-job','download_direct_url','queued',0,?1,1,'late.log')",
            [serde_json::json!({"output_dir": old_root.join("late")}).to_string()],
        )
        .unwrap();
        drop(conn);

        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("a prepared snapshot must not omit later matching destinations");
        assert!(error.to_string().contains("prepared snapshot is stale"));
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        let persisted = root_rebind_receipt_status(&paths, &receipt.id).unwrap();
        assert_ne!(persisted.status, "applied");
        let conn = db::open_readonly(&paths).unwrap();
        let root: String = conn
            .query_row(
                "SELECT root_path FROM video_library WHERE id='late-library'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(root, old_root_text);
    }

    #[test]
    fn apply_rejects_feature_root_created_after_prepare() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.mkv"), b"identity").unwrap();
        std::fs::write(target.join("identity.mkv"), b"identity").unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.mkv").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(&paths, &old_root_text, &target, &[]).unwrap();
        config::save_feature_storage_roots_config(
            &paths,
            &FeatureStorageRootsConfig {
                video_root: Some(old_root_text.clone()),
                ..FeatureStorageRootsConfig::default()
            },
        )
        .unwrap();

        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("a new matching feature root invalidates prepare");
        assert!(error.to_string().contains("feature video_root now matches"));
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        assert_eq!(
            config::load_feature_storage_roots_config(&paths)
                .unwrap()
                .video_root,
            Some(old_root_text)
        );
    }

    #[test]
    fn apply_reopens_and_hashes_alias_backup_before_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.mkv"), b"identity").unwrap();
        std::fs::write(target.join("identity.mkv"), b"identity").unwrap();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.mkv").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(&paths, &old_root.to_string_lossy(), &target, &[])
            .expect("prepare with alias backup");
        assert!(receipt.backup.aliases_config_verified);
        assert!(!receipt.backup.aliases_config_sha256.is_empty());
        let backed_up: RootAliasesConfig = serde_json::from_slice(
            &std::fs::read(&receipt.backup.aliases_config_path).expect("alias backup"),
        )
        .expect("reopened alias backup");
        assert!(backed_up.aliases.is_empty());

        std::fs::write(
            &receipt.backup.aliases_config_path,
            b"{\"schema_version\":1,\"aliases\":[]}",
        )
        .expect("tamper alias backup");
        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("tampered backup must stop before alias activation");
        assert!(error.to_string().contains("backup hash changed"));
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        assert_eq!(
            root_rebind_receipt_status(&paths, &receipt.id)
                .unwrap()
                .status,
            "prepared"
        );
    }

    #[test]
    fn apply_reopens_sqlite_backup_before_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.mkv"), b"identity").unwrap();
        std::fs::write(target.join("identity.mkv"), b"identity").unwrap();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.mkv").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        let receipt = prepare_root_rebind(&paths, &old_root.to_string_lossy(), &target, &[])
            .expect("prepare with SQLite backup");
        let replacement_path = dir.path().join("different-valid.sqlite");
        let replacement = Connection::open(&replacement_path).unwrap();
        replacement
            .execute_batch(
                "CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES('valid');",
            )
            .unwrap();
        drop(replacement);
        std::fs::copy(&replacement_path, &receipt.backup.sqlite_path)
            .expect("replace SQLite backup with another valid database");

        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("corrupted SQLite backup must stop before mutation");
        assert!(error.to_string().contains("SQLite backup hash changed"));
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        assert_eq!(
            root_rebind_receipt_status(&paths, &receipt.id)
                .unwrap()
                .status,
            "prepared"
        );
    }

    #[test]
    fn apply_reopens_feature_config_backup_before_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let old_root = dir.path().join("old");
        let target = dir.path().join("target");
        std::fs::create_dir_all(&old_root).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(old_root.join("identity.mkv"), b"identity").unwrap();
        std::fs::write(target.join("identity.mkv"), b"identity").unwrap();
        let old_root_text = old_root.to_string_lossy().to_string();
        let conn = db::write_context(&paths).unwrap();
        db::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('identity',1,'local_file','file://identity','Identity',?1)",
            [old_root.join("identity.mkv").to_string_lossy().to_string()],
        )
        .unwrap();
        drop(conn);
        config::save_feature_storage_roots_config(
            &paths,
            &FeatureStorageRootsConfig {
                video_root: Some(old_root_text.clone()),
                ..FeatureStorageRootsConfig::default()
            },
        )
        .unwrap();
        let receipt = prepare_root_rebind(&paths, &old_root_text, &target, &[])
            .expect("prepare with feature config backup");
        let backup_path = receipt
            .backup
            .feature_config_path
            .as_deref()
            .expect("feature config backup path");
        let mut backed_up: FeatureStorageRootsConfig =
            serde_json::from_slice(&std::fs::read(backup_path).unwrap()).unwrap();
        backed_up.video_root = Some(target.to_string_lossy().to_string());
        std::fs::write(backup_path, serde_json::to_vec_pretty(&backed_up).unwrap())
            .expect("tamper feature config backup");

        let error = apply_prepared_root_rebind(&paths, &receipt.id, None)
            .expect_err("changed feature config backup must stop before mutation");
        assert!(error.to_string().contains("feature config backup"));
        assert!(load_root_aliases(&paths).unwrap().aliases.is_empty());
        assert_eq!(
            config::load_feature_storage_roots_config(&paths)
                .unwrap()
                .video_root,
            Some(old_root_text)
        );
        assert_eq!(
            root_rebind_receipt_status(&paths, &receipt.id)
                .unwrap()
                .status,
            "prepared"
        );
    }

    #[test]
    fn six_figure_identity_selection_caps_filesystem_probes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        let old_root = dir.path().join("old");
        std::fs::create_dir_all(&old_root).unwrap();
        for index in 0..MAX_CANONICAL_IDENTITY_CANDIDATE_PROBES {
            std::fs::write(old_root.join(format!("item-{index:06}.mkv")), b"identity").unwrap();
        }
        let mut conn = db::write_context(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut insert = tx
                .prepare("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'local_file',?2,?3,?4)")
                .unwrap();
            for index in 0..140_000_u32 {
                let name = format!("item-{index:06}.mkv");
                insert
                    .execute(params![
                        format!("item-{index}"),
                        format!("file://{name}"),
                        name,
                        old_root
                            .join(format!("item-{index:06}.mkv"))
                            .to_string_lossy()
                            .to_string()
                    ])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
        drop(conn);
        let cancellation = AtomicBool::new(false);
        let (selected, probe_count) =
            canonical_identity_evidence_paths(&paths, &old_root, &cancellation).unwrap();
        assert_eq!(selected.len(), CANONICAL_IDENTITY_SAMPLE_COUNT);
        assert_eq!(probe_count, MAX_CANONICAL_IDENTITY_CANDIDATE_PROBES);
    }
}
