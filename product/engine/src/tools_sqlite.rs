use super::*;

pub(super) fn require_exact_committed_provider_identity_lineage(
    paths: &AppPaths,
    identity: &ProviderInstalledIdentity,
) -> Result<()> {
    if identity.lineage_attempt_id.is_empty() || identity.commit_nonce.is_empty() {
        return Err(EngineError::InstallFailed(
            "provider installed identity is not bound to v48 committed lineage".to_string(),
        ));
    }
    let conn = crate::db::open_readonly(paths)?;
    let bound: i64 = conn.query_row(
        "SELECT COUNT(*) FROM provider_install_lineage lineage
         WHERE lineage.attempt_id=?1 AND lineage.commit_nonce=?2
           AND lineage.phase='committed' AND lineage.install_generation=?3
           AND lineage.node_directory_identity=?4
           AND lineage.provider_directory_identity=?5
           AND lineage.node_tree_sha256=?6 AND lineage.provider_tree_sha256=?7",
        rusqlite::params![
            identity.lineage_attempt_id,
            identity.commit_nonce,
            identity.install_generation,
            identity.node_directory_identity,
            identity.provider_directory_identity,
            identity.node_tree_sha256,
            identity.provider_tree_sha256,
        ],
        |row| row.get(0),
    )?;
    if bound != 1 {
        return Err(EngineError::InstallFailed(
            "provider installed identity has no exact committed v48 lineage".to_string(),
        ));
    }
    Ok(())
}

fn adopt_embedded_complete_provider_payload(paths: &AppPaths) -> Result<()> {
    adopt_embedded_complete_provider_payload_with_progress(paths, None)
}

pub(super) fn commit_adopted_provider_identity(
    paths: &AppPaths,
    verified: ProviderInstalledIdentity,
) -> Result<()> {
    #[cfg(test)]
    crate::db::ensure_schema(paths)?;
    if let Some(existing) = load_provider_installed_identity(paths)? {
        let legacy_unbound =
            existing.lineage_attempt_id.is_empty() && existing.commit_nonce.is_empty();
        if !legacy_unbound {
            if existing.install_generation == verified.install_generation
                && existing.node_directory_identity == verified.node_directory_identity
                && existing.provider_directory_identity == verified.provider_directory_identity
                && existing
                    .node_tree_sha256
                    .eq_ignore_ascii_case(&verified.node_tree_sha256)
                && existing
                    .provider_tree_sha256
                    .eq_ignore_ascii_case(&verified.provider_tree_sha256)
            {
                return Ok(());
            }
            require_exact_committed_provider_identity_lineage(paths, &existing)?;
            if existing.install_generation != verified.install_generation
                || !existing
                    .node_tree_sha256
                    .eq_ignore_ascii_case(&verified.node_tree_sha256)
                || !existing
                    .provider_tree_sha256
                    .eq_ignore_ascii_case(&verified.provider_tree_sha256)
            {
                return Err(EngineError::InstallFailed(
                    "provider installed identity conflicts with the authenticated destination bytes"
                        .to_string(),
                ));
            }
            // A managed-runtime update or reinstall publishes the same executable-pinned bytes
            // into a new immutable generation, so its directory object identities legitimately
            // change. The caller has already authenticated both complete trees against the
            // executable pins. Commit a fresh lineage for those exact bytes; never carry the old
            // directory identities across generations.
        }
        if legacy_unbound
            && (existing.install_generation != verified.install_generation
                || existing.node_directory_identity != verified.node_directory_identity
                || existing.provider_directory_identity != verified.provider_directory_identity
                || !existing
                    .node_tree_sha256
                    .eq_ignore_ascii_case(&verified.node_tree_sha256)
                || !existing
                    .provider_tree_sha256
                    .eq_ignore_ascii_case(&verified.provider_tree_sha256))
        {
            return Err(EngineError::InstallFailed(
                "legacy provider identity does not match the executable-pinned destination bytes"
                    .to_string(),
            ));
        }
    }

    let attempt_id = uuid::Uuid::new_v4().to_string();
    let commit_nonce = random_provider_authority_nonce();
    let ownership_token_digest = provider_ownership_token_digest(&format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    ));
    let stage_root = paths
        .tools_dir()
        .join(format!("youtube_po_provider_stage_{attempt_id}"));
    let current_pid = std::process::id();
    let current_process_identity = provider_process_identity(current_pid).ok_or_else(|| {
        EngineError::InstallFailed(
            "could not establish offline provider adoption process identity".to_string(),
        )
    })?;
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let owners: i64 = tx.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| {
        row.get(0)
    })?;
    let unresolved: i64 = tx.query_row(
        "SELECT COUNT(*) FROM provider_install_lineage lineage
         WHERE NOT EXISTS(
           SELECT 1 FROM provider_installed_identity identity
           WHERE identity.singleton=1
             AND identity.lineage_attempt_id=lineage.attempt_id
             AND identity.commit_nonce=lineage.commit_nonce
             AND lineage.phase='committed'
         )",
        [],
        |row| row.get(0),
    )?;
    if owners != 0 || unresolved != 0 {
        return Err(EngineError::InstallFailed(
            "offline provider adoption refused active or unresolved install lineage".to_string(),
        ));
    }
    let timestamp = now_ms();
    tx.execute(
        "INSERT INTO provider_install_lineage(
           attempt_id,stage_root,phase,updated_at_ms,ownership_token_digest,commit_nonce,install_generation
         ) VALUES(?1,?2,'prepared',?3,?4,?5,?6)",
        rusqlite::params![
            attempt_id,
            stage_root.to_string_lossy(),
            timestamp,
            ownership_token_digest,
            commit_nonce,
            verified.install_generation,
        ],
    )?;
    tx.execute(
        "INSERT INTO provider_install_owner(
           singleton,attempt_id,acquired_at_ms,updated_at_ms,owner_pid,owner_process_identity,commit_nonce
         ) VALUES(1,?1,?2,?2,?3,?4,?5)",
        rusqlite::params![
            attempt_id,
            timestamp,
            current_pid,
            current_process_identity,
            commit_nonce,
        ],
    )?;
    tx.execute(
        "UPDATE provider_install_lineage SET
           node_directory_identity=?1,provider_directory_identity=?2,
           node_tree_sha256=?3,provider_tree_sha256=?4
         WHERE attempt_id=?5 AND phase='prepared'",
        rusqlite::params![
            verified.node_directory_identity,
            verified.provider_directory_identity,
            verified.node_tree_sha256,
            verified.provider_tree_sha256,
            attempt_id,
        ],
    )?;
    for (before, after) in [
        ("prepared", "node_publish_intent"),
        ("node_publish_intent", "node_published"),
        ("node_published", "provider_publish_intent"),
        ("provider_publish_intent", "provider_published"),
        ("provider_published", "committed"),
    ] {
        let changed = tx.execute(
            "UPDATE provider_install_lineage SET phase=?1,updated_at_ms=?2
             WHERE attempt_id=?3 AND phase=?4",
            rusqlite::params![after, now_ms(), attempt_id, before],
        )?;
        if changed != 1 {
            return Err(EngineError::InstallFailed(
                "offline provider adoption lost its legal lineage transition".to_string(),
            ));
        }
    }
    tx.execute(
        "INSERT INTO provider_installed_identity(
           singleton,lineage_attempt_id,commit_nonce,install_generation,
           node_directory_identity,provider_directory_identity,node_tree_sha256,
           provider_tree_sha256,committed_at_ms
         ) VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(singleton) DO UPDATE SET
           lineage_attempt_id=excluded.lineage_attempt_id,
           commit_nonce=excluded.commit_nonce,
           install_generation=excluded.install_generation,
           node_directory_identity=excluded.node_directory_identity,
           provider_directory_identity=excluded.provider_directory_identity,
           node_tree_sha256=excluded.node_tree_sha256,
           provider_tree_sha256=excluded.provider_tree_sha256,
           committed_at_ms=excluded.committed_at_ms",
        rusqlite::params![
            attempt_id,
            commit_nonce,
            verified.install_generation,
            verified.node_directory_identity,
            verified.provider_directory_identity,
            verified.node_tree_sha256,
            verified.provider_tree_sha256,
            now_ms(),
        ],
    )?;
    tx.execute(
        "DELETE FROM provider_install_owner
         WHERE singleton=1 AND attempt_id=?1 AND commit_nonce=?2",
        rusqlite::params![attempt_id, commit_nonce],
    )?;
    tx.execute(
        "DELETE FROM provider_install_lineage
         WHERE phase='committed' AND attempt_id<>?1
           AND NOT EXISTS(
             SELECT 1 FROM provider_installed_identity identity
             WHERE identity.lineage_attempt_id=provider_install_lineage.attempt_id
               AND identity.commit_nonce=provider_install_lineage.commit_nonce
           )",
        [attempt_id.as_str()],
    )?;
    tx.commit()?;
    // WP-0321 S3: a commit here means the provider was freshly installed, reinstalled, or
    // repaired; the previous receipt no longer describes trustworthy on-disk bytes.
    delete_provider_tree_identity_receipt(&paths.youtube_po_provider_server_dir());
    Ok(())
}

fn claim_provider_install_owner(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    ownership_token_digest: &str,
    commit_nonce: &str,
) -> Result<()> {
    if commit_nonce.len() < 32 {
        return Err(EngineError::InstallFailed(
            "provider install commit nonce is invalid".to_string(),
        ));
    }
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let owner = match tx.query_row(
        "SELECT attempt_id,owner_pid,owner_process_identity,commit_nonce FROM provider_install_owner WHERE singleton=1",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    ) {
        Ok(value) => Some(value),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(error) => return Err(error.into()),
    };
    let current_pid = std::process::id();
    let current_process_identity = provider_process_identity(current_pid).ok_or_else(|| {
        EngineError::InstallFailed(
            "could not establish the provider install owner process identity".to_string(),
        )
    })?;
    if let Some((owner, owner_pid, owner_process_identity, owner_commit_nonce)) = owner.as_ref() {
        if owner != attempt_id {
            return Err(EngineError::InstallFailed(format!(
                "provider install is already owned by active attempt {owner}; explicit recovery is required"
            )));
        }
        if *owner_pid != current_pid || owner_process_identity != &current_process_identity {
            return Err(EngineError::InstallFailed(
                "provider install owner process identity does not match this process".to_string(),
            ));
        }
        let (existing_root, existing_phase, existing_token_digest) = tx.query_row(
            "SELECT stage_root,phase,ownership_token_digest FROM provider_install_lineage WHERE attempt_id=?1",
            [attempt_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?;
        if Path::new(&existing_root) != stage_root
            || existing_phase != "prepared"
            || existing_token_digest != ownership_token_digest
            || owner_commit_nonce != commit_nonce
        {
            return Err(EngineError::InstallFailed(
                "provider install owner cannot be re-claimed after publication began".to_string(),
            ));
        }
        tx.execute(
            "UPDATE provider_install_owner SET updated_at_ms=?1 WHERE singleton=1 AND attempt_id=?2",
            rusqlite::params![now_ms(), attempt_id],
        )?;
        tx.commit()?;
        let _ = write_provider_install_attempt_receipt(paths, attempt_id, &stage_root, "prepared");
        return Ok(());
    }

    let existing_lineages: i64 = tx.query_row(
        "SELECT COUNT(*) FROM provider_install_lineage lineage
         WHERE NOT EXISTS(
           SELECT 1 FROM provider_installed_identity identity
           WHERE identity.singleton=1
             AND identity.lineage_attempt_id=lineage.attempt_id
             AND identity.commit_nonce=lineage.commit_nonce
             AND lineage.phase='committed'
         )",
        [],
        |row| row.get(0),
    )?;
    if existing_lineages != 0 {
        return Err(EngineError::InstallFailed(
            "unowned provider install lineage requires explicit recovery".to_string(),
        ));
    }
    let timestamp = now_ms();
    tx.execute(
        "INSERT INTO provider_install_lineage(attempt_id,stage_root,phase,updated_at_ms,ownership_token_digest,commit_nonce,install_generation) VALUES(?1,?2,'prepared',?3,?4,?5,?6)",
        rusqlite::params![attempt_id, stage_root.to_string_lossy(), timestamp, ownership_token_digest, commit_nonce, provider_install_generation()],
    )?;
    tx.execute(
        "INSERT INTO provider_install_owner(singleton,attempt_id,acquired_at_ms,updated_at_ms,owner_pid,owner_process_identity,commit_nonce) VALUES(1,?1,?2,?2,?3,?4,?5)",
        rusqlite::params![attempt_id, timestamp, current_pid, current_process_identity, commit_nonce],
    )?;
    tx.commit()?;
    let _ = write_provider_install_attempt_receipt(paths, attempt_id, &stage_root, "prepared");
    Ok(())
}

fn persist_provider_install_lineage(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    phase: &str,
) -> Result<()> {
    if !PROVIDER_INSTALL_PHASES.contains(&phase) {
        return Err(EngineError::InstallFailed(
            "provider install lineage has an invalid phase".to_string(),
        ));
    }
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let owner = match tx.query_row(
        "SELECT attempt_id,commit_nonce FROM provider_install_owner WHERE singleton=1",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ) {
        Ok(value) => value,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            return Err(EngineError::InstallFailed(
                "provider install lineage has no authoritative owner".to_string(),
            ))
        }
        Err(error) => return Err(error.into()),
    };
    if owner.0 != attempt_id {
        return Err(EngineError::InstallFailed(
            "provider install lineage update was rejected for a non-owner attempt".to_string(),
        ));
    }
    let existing = match tx.query_row(
        "SELECT stage_root,phase,install_generation,ownership_token_digest,node_directory_identity,provider_directory_identity,node_tree_sha256,provider_tree_sha256,commit_nonce FROM provider_install_lineage WHERE attempt_id=?1",
        [attempt_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
            ))
        },
    ) {
        Ok(value) => Some(value),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(error) => return Err(error.into()),
    };
    if let Some((
        existing_root,
        existing_phase,
        install_generation,
        ownership_token_digest,
        node_directory_identity,
        provider_directory_identity,
        node_tree_sha256,
        provider_tree_sha256,
        commit_nonce,
    )) = existing.as_ref()
    {
        if Path::new(existing_root) != stage_root
            || !provider_phase_transition_allowed(Some(existing_phase), phase)
            || commit_nonce != &owner.1
        {
            return Err(EngineError::InstallFailed(
                "provider install lineage phase/root transition was rejected".to_string(),
            ));
        }
        if phase != "prepared"
            && [
                install_generation,
                ownership_token_digest,
                node_directory_identity,
                provider_directory_identity,
                node_tree_sha256,
                provider_tree_sha256,
            ]
            .iter()
            .any(|value| value.is_empty())
        {
            return Err(EngineError::InstallFailed(
                "provider publication requires generation, sealed token, directory, and complete-tree identities"
                    .to_string(),
            ));
        }
    } else if !provider_phase_transition_allowed(None, phase) {
        return Err(EngineError::InstallFailed(
            "provider install lineage must begin in prepared phase".to_string(),
        ));
    } else {
        return Err(EngineError::InstallFailed(
            "provider install owner references a missing lineage".to_string(),
        ));
    }
    let updated = tx.execute(
        "UPDATE provider_install_lineage SET phase=?1,updated_at_ms=?2 WHERE attempt_id=?3 AND stage_root=?4",
        rusqlite::params![phase, now_ms(), attempt_id, stage_root.to_string_lossy()],
    )?;
    if updated != 1 {
        return Err(EngineError::InstallFailed(
            "provider install lineage update did not affect its exact authoritative row"
                .to_string(),
        ));
    }
    tx.commit()?;
    let _ = write_provider_install_attempt_receipt(paths, attempt_id, &stage_root, phase);
    Ok(())
}

fn seal_provider_install_lineage(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    ownership_token_digest: &str,
    node_directory_identity: &str,
    provider_directory_identity: &str,
    node_tree_sha256: &str,
    provider_tree_sha256: &str,
) -> Result<()> {
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE provider_install_lineage
         SET ownership_token_digest=?1,node_directory_identity=?2,
             provider_directory_identity=?3,node_tree_sha256=?4,
             provider_tree_sha256=?5,updated_at_ms=?6
         WHERE attempt_id=?7 AND stage_root=?8 AND phase='prepared'
           AND EXISTS(SELECT 1 FROM provider_install_owner owner
                      WHERE owner.singleton=1 AND owner.attempt_id=?7
                        AND owner.commit_nonce=provider_install_lineage.commit_nonce)",
        rusqlite::params![
            ownership_token_digest,
            node_directory_identity,
            provider_directory_identity,
            node_tree_sha256,
            provider_tree_sha256,
            now_ms(),
            attempt_id,
            stage_root.to_string_lossy(),
        ],
    )?;
    if changed != 1 {
        return Err(EngineError::InstallFailed(
            "provider install lineage could not be sealed before publication".to_string(),
        ));
    }
    tx.commit()?;
    Ok(())
}

fn commit_provider_installed_identity(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
) -> Result<ProviderIdentityCommitOutcome> {
    commit_provider_installed_identity_with_receipt(
        paths,
        attempt_id,
        stage_root,
        |paths, attempt, root| {
            write_provider_install_attempt_receipt(paths, attempt, root, "committed")
        },
    )
}

fn commit_provider_installed_identity_with_receipt<W>(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    write_receipt: W,
) -> Result<ProviderIdentityCommitOutcome>
where
    W: FnOnce(&AppPaths, &str, &Path) -> Result<()>,
{
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let identity = tx.query_row(
        "SELECT node_directory_identity,provider_directory_identity,node_tree_sha256,provider_tree_sha256,commit_nonce
         FROM provider_install_lineage
         WHERE attempt_id=?1 AND stage_root=?2 AND phase='provider_published'
           AND EXISTS(SELECT 1 FROM provider_install_owner owner
                      WHERE owner.singleton=1 AND owner.attempt_id=?1)",
        rusqlite::params![attempt_id, stage_root.to_string_lossy()],
        |row| {
            Ok(ProviderInstalledIdentity {
                lineage_attempt_id: attempt_id.to_string(),
                commit_nonce: row.get(4)?,
                install_generation: provider_install_generation(),
                node_directory_identity: row.get(0)?,
                provider_directory_identity: row.get(1)?,
                node_tree_sha256: row.get(2)?,
                provider_tree_sha256: row.get(3)?,
            })
        },
    )?;
    let changed = tx.execute(
        "UPDATE provider_install_lineage SET phase='committed',updated_at_ms=?1
         WHERE attempt_id=?2 AND phase='provider_published'",
        rusqlite::params![now_ms(), attempt_id],
    )?;
    if changed != 1 {
        return Err(EngineError::InstallFailed(
            "provider installed identity commit lost its publication lineage".to_string(),
        ));
    }
    tx.execute(
        "INSERT INTO provider_installed_identity(
           singleton,lineage_attempt_id,commit_nonce,install_generation,
           node_directory_identity,provider_directory_identity,
           node_tree_sha256,provider_tree_sha256,committed_at_ms
         ) VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(singleton) DO UPDATE SET
           lineage_attempt_id=excluded.lineage_attempt_id,
           commit_nonce=excluded.commit_nonce,
           install_generation=excluded.install_generation,
           node_directory_identity=excluded.node_directory_identity,
           provider_directory_identity=excluded.provider_directory_identity,
           node_tree_sha256=excluded.node_tree_sha256,
           provider_tree_sha256=excluded.provider_tree_sha256,
           committed_at_ms=excluded.committed_at_ms",
        rusqlite::params![
            identity.lineage_attempt_id,
            identity.commit_nonce,
            identity.install_generation,
            identity.node_directory_identity,
            identity.provider_directory_identity,
            identity.node_tree_sha256,
            identity.provider_tree_sha256,
            now_ms(),
        ],
    )?;
    tx.execute(
        "DELETE FROM provider_install_lineage
         WHERE phase='committed' AND attempt_id<>?1
           AND NOT EXISTS(
             SELECT 1 FROM provider_installed_identity identity
             WHERE identity.lineage_attempt_id=provider_install_lineage.attempt_id
               AND identity.commit_nonce=provider_install_lineage.commit_nonce
           )",
        [attempt_id],
    )?;
    tx.commit()?;
    let receipt_written = write_receipt(paths, attempt_id, &stage_root).is_ok();
    Ok(ProviderIdentityCommitOutcome {
        committed: true,
        receipt_written,
    })
}

pub(super) fn load_provider_installed_identity(paths: &AppPaths) -> Result<Option<ProviderInstalledIdentity>> {
    let conn = crate::db::open_readonly(paths)?;
    match conn.query_row(
        "SELECT lineage_attempt_id,commit_nonce,install_generation,
                node_directory_identity,provider_directory_identity,
                node_tree_sha256,provider_tree_sha256
         FROM provider_installed_identity WHERE singleton=1",
        [],
        |row| {
            Ok(ProviderInstalledIdentity {
                lineage_attempt_id: row.get(0)?,
                commit_nonce: row.get(1)?,
                install_generation: row.get(2)?,
                node_directory_identity: row.get(3)?,
                provider_directory_identity: row.get(4)?,
                node_tree_sha256: row.get(5)?,
                provider_tree_sha256: row.get(6)?,
            })
        },
    ) {
        Ok(identity) => Ok(Some(identity)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn prepare_governed_provider_replacement(
    paths: &AppPaths,
    attempt_id: &str,
) -> Result<Option<ManagedProviderReplacementGuard>> {
    let final_node = paths.node_runtime_dir();
    let final_provider = paths.youtube_po_provider_dir();
    if !final_node.exists() && !final_provider.exists() {
        return Ok(None);
    }
    if !final_node.is_dir() || !final_provider.is_dir() {
        return Err(EngineError::InstallFailed(
            "provider replacement requires both exact managed final directories".to_string(),
        ));
    }
    let identity = load_provider_installed_identity(paths)?.ok_or_else(|| {
        EngineError::InstallFailed(
            "provider replacement refused final directories without installed identity".to_string(),
        )
    })?;
    authenticate_stored_managed_provider_identity_at(
        paths,
        &identity,
        &final_node,
        &final_provider,
    )?;
    let archive_root = managed_provider_replacement_archive_root(paths, attempt_id)?;
    if archive_root.exists() {
        return Err(EngineError::InstallFailed(
            "provider replacement archive already exists for this attempt".to_string(),
        ));
    }
    std::fs::create_dir(&archive_root)?;
    let archived_node = archive_root.join("node");
    let archived_provider = archive_root.join("provider");
    std::fs::rename(&final_node, &archived_node)?;
    if let Err(error) = std::fs::rename(&final_provider, &archived_provider) {
        let _ = std::fs::rename(&archived_node, &final_node);
        let _ = std::fs::remove_dir(&archive_root);
        return Err(error.into());
    }
    if let Err(error) = authenticate_stored_managed_provider_identity_at(
        paths,
        &identity,
        &archived_node,
        &archived_provider,
    ) {
        let _ = std::fs::rename(&archived_provider, &final_provider);
        let _ = std::fs::rename(&archived_node, &final_node);
        let _ = std::fs::remove_dir(&archive_root);
        return Err(error);
    }
    Ok(Some(ManagedProviderReplacementGuard {
        final_node,
        final_provider,
        archived_node,
        archived_provider,
        armed: true,
    }))
}

pub(super) fn load_provider_install_lineage(paths: &AppPaths) -> Result<Option<ProviderInstallLineage>> {
    let conn = crate::db::open_readonly(paths)?;
    let unresolved_lineage_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM provider_install_lineage lineage
         WHERE NOT EXISTS(
           SELECT 1 FROM provider_installed_identity identity
           WHERE identity.singleton=1
             AND identity.lineage_attempt_id=lineage.attempt_id
             AND identity.commit_nonce=lineage.commit_nonce
             AND lineage.phase='committed'
         )",
        [],
        |row| row.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT lineage.attempt_id,lineage.stage_root,lineage.phase,
                lineage.install_generation,lineage.ownership_token_digest,lineage.node_directory_identity,
                lineage.provider_directory_identity,lineage.node_tree_sha256,
                lineage.provider_tree_sha256,lineage.commit_nonce,
                owner.owner_pid,owner.owner_process_identity
         FROM provider_install_owner owner
         JOIN provider_install_lineage lineage ON lineage.attempt_id=owner.attempt_id
         WHERE owner.singleton=1",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ProviderInstallLineage {
                attempt_id: row.get(0)?,
                stage_root: PathBuf::from(row.get::<_, String>(1)?),
                phase: row.get(2)?,
                install_generation: row.get(3)?,
                ownership_token_digest: row.get(4)?,
                node_directory_identity: row.get(5)?,
                provider_directory_identity: row.get(6)?,
                node_tree_sha256: row.get(7)?,
                provider_tree_sha256: row.get(8)?,
                commit_nonce: row.get(9)?,
                owner_pid: row.get(10)?,
                owner_process_identity: row.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let single_settled_committed_owner =
        rows.len() == 1 && unresolved_lineage_count == 0 && rows[0].phase == "committed";
    if rows.len() > 1
        || (rows.is_empty() && unresolved_lineage_count != 0)
        || (!rows.is_empty() && unresolved_lineage_count != 1 && !single_settled_committed_owner)
    {
        return Err(EngineError::InstallFailed(
            "provider install lineage has no unambiguous authoritative owner; explicit recovery is required"
                .to_string(),
        ));
    }
    Ok(rows.into_iter().next())
}

pub(super) fn delete_provider_install_lineage(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    let conn = crate::db::write_context(paths)?;
    conn.execute(
        "DELETE FROM provider_install_lineage WHERE attempt_id=?1",
        [attempt_id],
    )?;
    Ok(())
}

pub(super) fn release_provider_install_owner(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "DELETE FROM provider_install_owner
         WHERE singleton=1 AND attempt_id=?1
           AND EXISTS(
             SELECT 1 FROM provider_install_lineage lineage
             WHERE lineage.attempt_id=?1 AND lineage.phase='committed'
               AND lineage.commit_nonce=provider_install_owner.commit_nonce
           )",
        [attempt_id],
    )?;
    if changed != 1 {
        return Err(EngineError::InstallFailed(
            "provider committed owner release lost its exact lineage".to_string(),
        ));
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn abort_prepublication_provider_install(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let state = match tx.query_row(
        "SELECT lineage.stage_root,lineage.phase,owner.owner_pid,owner.owner_process_identity
         FROM provider_install_owner owner
         JOIN provider_install_lineage lineage ON lineage.attempt_id=owner.attempt_id
         WHERE owner.singleton=1 AND owner.attempt_id=?1
           AND owner.commit_nonce=lineage.commit_nonce",
        [attempt_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u32>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    ) {
        Ok(value) => Some(value),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(error) => return Err(error.into()),
    };
    let Some((stage_root, phase, owner_pid, owner_process_identity)) = state else {
        return Ok(());
    };
    if phase != "prepared"
        || owner_pid != std::process::id()
        || provider_process_identity(owner_pid).as_deref() != Some(owner_process_identity.as_str())
    {
        return Err(EngineError::InstallFailed(
            "provider prepublication cleanup refused non-prepared or foreign owner".to_string(),
        ));
    }
    tx.execute(
        "DELETE FROM provider_install_owner WHERE singleton=1 AND attempt_id=?1",
        [attempt_id],
    )?;
    tx.execute(
        "DELETE FROM provider_install_lineage WHERE attempt_id=?1 AND phase='prepared'",
        [attempt_id],
    )?;
    tx.commit()?;
    drop(conn);
    let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
    let stage_root = PathBuf::from(stage_root);
    if stage_root.exists() {
        let _ = std::fs::remove_dir_all(stage_root);
    }
    Ok(())
}

fn abort_owned_provider_install_after_complete_rollback(
    paths: &AppPaths,
    attempt_id: &str,
) -> Result<()> {
    let lineage = load_provider_install_lineage(paths)?.ok_or_else(|| {
        EngineError::InstallFailed(
            "provider rollback cleanup could not find its durable lineage".to_string(),
        )
    })?;
    if lineage.attempt_id != attempt_id
        || lineage.phase == "committed"
        || lineage.owner_pid != std::process::id()
        || provider_process_identity(lineage.owner_pid).as_deref()
            != Some(lineage.owner_process_identity.as_str())
    {
        return Err(EngineError::InstallFailed(
            "provider rollback cleanup refused committed or foreign ownership".to_string(),
        ));
    }
    if paths.node_runtime_dir().exists() || paths.youtube_po_provider_dir().exists() {
        return Err(EngineError::InstallFailed(
            "provider rollback cleanup refused while a published destination remains".to_string(),
        ));
    }
    let stage_root = validated_provider_stage_root(paths, attempt_id, &lineage.stage_root)?;
    verify_published_directory_lineage(
        &stage_root.join("node"),
        &lineage.node_directory_identity,
        &lineage.node_tree_sha256,
        canonical_provider_node_tree_sha256_hex,
        "rolled-back Node",
    )?;
    verify_published_directory_lineage(
        &stage_root.join("provider"),
        &lineage.provider_directory_identity,
        &lineage.provider_tree_sha256,
        canonical_provider_application_tree_sha256_hex,
        "rolled-back provider",
    )?;

    let mut conn = crate::db::write_context(paths)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let owner_deleted = tx.execute(
        "DELETE FROM provider_install_owner
         WHERE singleton=1 AND attempt_id=?1 AND commit_nonce=?2",
        rusqlite::params![attempt_id, lineage.commit_nonce],
    )?;
    let lineage_deleted = tx.execute(
        "DELETE FROM provider_install_lineage
         WHERE attempt_id=?1 AND commit_nonce=?2 AND phase<>'committed'",
        rusqlite::params![attempt_id, lineage.commit_nonce],
    )?;
    if owner_deleted != 1 || lineage_deleted != 1 {
        return Err(EngineError::InstallFailed(
            "provider rollback cleanup lost its exact owner or lineage".to_string(),
        ));
    }
    tx.commit()?;
    drop(conn);
    let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
    std::fs::remove_dir_all(stage_root)?;
    Ok(())
}

#[cfg(windows)]
pub fn install_youtube_po_provider(paths: &AppPaths) -> Result<YoutubePoProviderInstallStatus> {
    reject_managed_runtime_mutation(paths, "YouTube provider download/install")?;
    let _lifecycle_guard = youtube_po_provider_lifecycle_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    paths.ensure_dirs()?;
    // This guard covers recovery as well as claim/download/publication. Without it, a second
    // process can observe the first process's durable owner and incorrectly "recover" a live
    // attempt by deleting its staging tree before the singleton claim is reached.
    let _interprocess_guard = acquire_youtube_po_provider_install_interprocess_lock(
        paths,
        YOUTUBE_PO_PROVIDER_INSTALL_LOCK_TIMEOUT_MS,
    )?;
    reconcile_interrupted_provider_install(paths)?;
    if paths.node_runtime_dir().exists() || paths.youtube_po_provider_dir().exists() {
        let legacy_or_absent = load_provider_installed_identity(paths)?.is_none_or(|identity| {
            identity.lineage_attempt_id.is_empty() && identity.commit_nonce.is_empty()
        });
        if legacy_or_absent {
            // A v47/fresh-profile identity is never accepted in place. Exact executable-pinned
            // final bytes are first bound through the legal v48 transaction, after which the
            // ordinary governed replacement protocol can preserve them during a reinstall.
            adopt_embedded_complete_provider_payload(paths)?;
        }
    }
    clear_provider_node_modules_process_attestation(&paths.youtube_po_provider_server_dir());
    let manifest = pinned_dependency_manifest::manifest();
    let node_pin = &manifest.node_windows;
    let provider_pin = &manifest.youtube_po_provider;
    let attempt_id = uuid::Uuid::new_v4().to_string();
    let ownership_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let ownership_token_digest = provider_ownership_token_digest(&ownership_token);
    let commit_nonce = random_provider_authority_nonce();
    let stage_root = paths
        .tools_dir()
        .join(format!("youtube_po_provider_stage_{attempt_id}"));
    // The SQLite singleton is acquired before staging or network work and remains the durable
    // ownership record. The named mutex above prevents another live process from misclassifying
    // that owner as an interrupted attempt while this installation is still running.
    claim_provider_install_owner(
        paths,
        &attempt_id,
        &stage_root,
        &ownership_token_digest,
        &commit_nonce,
    )?;
    let mut operation_guard = ProviderInstallOperationGuard::new(paths, &attempt_id);
    let replacement_guard = prepare_governed_provider_replacement(paths, &attempt_id)?;
    let node_stage = stage_root.join("node");
    let provider_stage = stage_root.join("provider");
    let plugin_stage = provider_stage.join("plugin");
    let server_stage = provider_stage.join("server");
    std::fs::create_dir_all(&stage_root)?;
    let stage_guard = AttemptDirectoryGuard::new(stage_root.clone());

    let node_zip = stage_root.join("node.zip");
    download_verified_file(
        &node_pin.url,
        &node_zip,
        node_pin.file_bytes,
        &node_pin.sha256_hex,
        "Node LTS",
    )?;
    extract_zip_strip_prefix(
        &node_zip,
        &node_stage,
        &format!("node-v{}-win-x64/", node_pin.version),
    )?;
    for (path, expected) in [
        (
            node_stage.join("node.exe"),
            node_pin.node_exe_sha256_hex.as_str(),
        ),
        (
            node_stage.join("npm.cmd"),
            node_pin.npm_cmd_sha256_hex.as_str(),
        ),
    ] {
        let actual = file_sha256_hex(&path).unwrap_or_default();
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(EngineError::HashMismatch {
                path,
                expected: expected.to_string(),
                actual,
            });
        }
    }
    let node_version = tool_version_first_line_with_arg(&node_stage.join("node.exe"), "--version")
        .ok_or_else(|| {
            EngineError::InstallFailed("pinned Node executable is not runnable".to_string())
        })?;
    if node_version.trim_start_matches('v') != node_pin.version {
        return Err(EngineError::InstallFailed(format!(
            "pinned Node version mismatch: expected {}, got {}",
            node_pin.version, node_version
        )));
    }
    let npm_version = tool_version_first_line_with_arg(&node_stage.join("npm.cmd"), "--version")
        .ok_or_else(|| {
            EngineError::InstallFailed("pinned npm executable is not runnable".to_string())
        })?;
    if npm_version != node_pin.npm_version {
        return Err(EngineError::InstallFailed(format!(
            "pinned npm version mismatch: expected {}, got {npm_version}",
            node_pin.npm_version
        )));
    }

    let plugin_zip = stage_root.join("provider_plugin.zip");
    download_verified_file(
        &provider_pin.plugin_url,
        &plugin_zip,
        provider_pin.plugin_file_bytes,
        &provider_pin.plugin_sha256_hex,
        "yt-dlp PO provider plugin",
    )?;
    std::fs::create_dir_all(&plugin_stage)?;
    extract_zip_strip_prefix(&plugin_zip, &plugin_stage, "")?;
    let extracted_plugin_tree =
        provider_plugin_tree_sha256_hex(&plugin_stage, &provider_pin.plugin_files_sha256)
            .ok_or_else(|| {
                EngineError::InstallFailed(
                    "extracted PO provider plugin tree does not match the exact reviewed file set"
                        .to_string(),
                )
            })?;
    if !extracted_plugin_tree.eq_ignore_ascii_case(&provider_pin.plugin_tree_sha256_hex) {
        return Err(EngineError::HashMismatch {
            path: plugin_stage.clone(),
            expected: provider_pin.plugin_tree_sha256_hex.clone(),
            actual: extracted_plugin_tree,
        });
    }

    let source_zip = stage_root.join("provider_source.zip");
    download_verified_file(
        &provider_pin.source_url,
        &source_zip,
        provider_pin.source_file_bytes,
        &provider_pin.source_sha256_hex,
        "PO provider source",
    )?;
    std::fs::create_dir_all(&server_stage)?;
    extract_zip_strip_prefix(
        &source_zip,
        &server_stage,
        &format!(
            "bgutil-ytdlp-pot-provider-{}/server/",
            provider_pin.source_commit
        ),
    )?;
    patch_po_provider_for_localhost(&server_stage)?;

    let lock_path = server_stage.join("package-lock.json");
    let embedded_lock = pinned_dependency_manifest::YOUTUBE_PO_PROVIDER_DERIVED_LOCK;
    if !provider_lock_matches_manifest(
        embedded_lock.as_bytes(),
        &provider_pin.derived_lock_sha256_hex,
    ) || !provider_lock_lifecycle_packages_are_exact(embedded_lock.as_bytes())
    {
        return Err(EngineError::InstallFailed(
            "embedded provider dependency lock failed its manifest hash or exact lifecycle-package policy"
                .to_string(),
        ));
    }
    let normalized_embedded_lock = embedded_lock.replace("\r\n", "\n");
    crate::persistence::atomic_write_text(&lock_path, &normalized_embedded_lock)?;
    let lock_hash = file_sha256_hex(&lock_path).unwrap_or_default();
    if !lock_hash.eq_ignore_ascii_case(&provider_pin.derived_lock_sha256_hex) {
        return Err(EngineError::HashMismatch {
            path: lock_path,
            expected: provider_pin.derived_lock_sha256_hex.clone(),
            actual: lock_hash,
        });
    }
    require_success(
        run_provider_npm(&node_stage, &server_stage, &provider_npm_ci_args())?,
        "provider reproducible npm install",
    )?;
    if !installed_provider_build_lifecycle_packages_are_exact(&server_stage) {
        return Err(EngineError::InstallFailed(
            "installed provider lifecycle-package identities do not match the reviewed lock"
                .to_string(),
        ));
    }
    let canvas_prebuilt = stage_root.join("canvas_prebuilt.tar.gz");
    download_verified_file(
        &provider_pin.canvas_prebuilt_url,
        &canvas_prebuilt,
        provider_pin.canvas_prebuilt_file_bytes,
        &provider_pin.canvas_prebuilt_sha256_hex,
        "provider canvas prebuilt",
    )?;
    install_provider_canvas_prebuilt(&canvas_prebuilt, &server_stage)?;
    require_success(
        crate::cmd::command(node_stage.join("node.exe"))
            .arg(
                server_stage
                    .join("node_modules")
                    .join("typescript")
                    .join("bin")
                    .join("tsc"),
            )
            .current_dir(&server_stage)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider TypeScript compiler failed to start: {error}"
                ))
            })?,
        "provider TypeScript build",
    )?;
    require_success(
        run_provider_npm(
            &node_stage,
            &server_stage,
            &["prune", "--omit=dev", "--ignore-scripts"],
        )?,
        "provider production dependency prune",
    )?;
    // npm is allowed to normalize package-lock.json during prune. Restore the same reviewed,
    // LF-canonical lock bytes used by the manifest hash so a CRLF checkout cannot publish a
    // different durable payload.
    crate::persistence::atomic_write_text(&lock_path, &normalized_embedded_lock)?;
    let restored_lock_hash = file_sha256_hex(&lock_path).unwrap_or_default();
    if !restored_lock_hash.eq_ignore_ascii_case(&provider_pin.derived_lock_sha256_hex) {
        return Err(EngineError::HashMismatch {
            path: lock_path.clone(),
            expected: provider_pin.derived_lock_sha256_hex.clone(),
            actual: restored_lock_hash,
        });
    }
    // npm's cache indexes/logs and TypeScript's incremental-build index contain run-specific
    // timestamps, staging paths, and ambient parent-workspace declarations. They are build inputs,
    // not runtime dependencies, and would make the sealed application tree location-dependent.
    remove_provider_build_only_artifacts(&server_stage)?;
    let installed_node_modules_tree = authenticate_provider_node_modules_tree(
        &server_stage.join("node_modules"),
        &provider_pin.node_modules_tree_sha256_hex,
    )?;
    if !server_stage.join("build").join("main.js").exists() {
        return Err(EngineError::InstallFailed(
            "provider build did not produce build/main.js".to_string(),
        ));
    }
    let built_entrypoint = server_stage.join("build").join("main.js");
    let built_entrypoint_hash = file_sha256_hex(&built_entrypoint).unwrap_or_default();
    if !built_entrypoint_hash.eq_ignore_ascii_case(&provider_pin.server_entrypoint_sha256_hex) {
        return Err(EngineError::HashMismatch {
            path: built_entrypoint,
            expected: provider_pin.server_entrypoint_sha256_hex.clone(),
            actual: built_entrypoint_hash,
        });
    }
    require_success(
        crate::cmd::command(node_stage.join("node.exe"))
            .args([
                "-e",
                "const c=require('canvas'); if(typeof c.createCanvas!=='function') process.exit(2); c.createCanvas(1,1).toBuffer();",
            ])
            .current_dir(&server_stage)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider canvas smoke probe failed to start: {error}"
                ))
            })?,
        "provider canvas smoke probe",
    )?;
    let provider_version_probe = require_success(
        crate::cmd::command(node_stage.join("node.exe"))
            .arg(server_stage.join("build").join("generate_once.js"))
            .arg("--version")
            .current_dir(&server_stage)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider version probe failed to start: {error}"
                ))
            })?,
        "provider generator version probe",
    )?;
    if String::from_utf8_lossy(&provider_version_probe.stdout).trim() != provider_pin.version {
        return Err(EngineError::InstallFailed(
            "provider executable version did not match the pinned source".to_string(),
        ));
    }
    crate::persistence::atomic_write_text(
        &server_stage.join(".production_audit_zero"),
        &format!("{}\n", provider_pin.derived_lock_sha256_hex),
    )?;
    crate::persistence::atomic_write_text(
        &plugin_stage.join(".plugin_archive_sha256"),
        &format!("{}\n", provider_pin.plugin_sha256_hex),
    )?;
    write_provider_ownership_marker(&node_stage, &attempt_id, &ownership_token)?;
    write_provider_ownership_marker(&provider_stage, &attempt_id, &ownership_token)?;
    let node_directory_identity = provider_directory_identity(&node_stage)?;
    let provider_directory_identity = provider_directory_identity(&provider_stage)?;
    let node_tree_sha256 =
        canonical_provider_node_tree_sha256_hex(&node_stage).map_err(|error| {
            EngineError::InstallFailed(format!(
                "complete pinned-derived Node distribution tree could not be sealed: {error}"
            ))
        })?;
    let provider_tree_sha256 = canonical_provider_application_tree_sha256_hex(&provider_stage)
        .map_err(|error| {
            EngineError::InstallFailed(format!(
                "complete pinned-derived provider application tree could not be sealed: {error}"
            ))
        })?;
    seal_provider_install_lineage(
        paths,
        &attempt_id,
        &stage_root,
        &ownership_token_digest,
        &node_directory_identity,
        &provider_directory_identity,
        &node_tree_sha256,
        &provider_tree_sha256,
    )?;
    persist_provider_install_lineage(paths, &attempt_id, &stage_root, "prepared")?;

    let final_node = paths.node_runtime_dir();
    let final_provider = paths.youtube_po_provider_dir();
    if let Some(parent) = final_node.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            EngineError::InstallFailed(format!(
                "could not prepare the managed Node publication parent {}: {error}",
                parent.display()
            ))
        })?;
    }
    // The operation guard remains armed until the first publication intent is durably committed.
    // A DB/callback failure here is still prepublication and must release the owner for immediate
    // same-process retry instead of manufacturing a live prepared owner that recovery refuses.
    enter_durable_provider_publication(&mut operation_guard, || {
        persist_provider_install_lineage(paths, &attempt_id, &stage_root, "node_publish_intent")
    })?;
    let publish_result = publish_provider_pair_with_checks(
        &node_stage,
        &provider_stage,
        &final_node,
        &final_provider,
        || Ok(()),
        || {
            persist_provider_install_lineage(paths, &attempt_id, &stage_root, "node_published")?;
            persist_provider_install_lineage(
                paths,
                &attempt_id,
                &stage_root,
                "provider_publish_intent",
            )
        },
        || {
            persist_provider_install_lineage(
                paths,
                &attempt_id,
                &stage_root,
                "provider_published",
            )?;
            // Publication changes the executable identity boundary. Re-authenticate the final
            // bytes after both attempt-owned directories are in place; only this exact result
            // may seed the current-process attestation used by readiness and launch.
            let final_tree = authenticate_provider_node_modules_tree(
                &paths.youtube_po_provider_server_dir().join("node_modules"),
                &installed_node_modules_tree,
            )?;
            attest_provider_node_modules_tree(
                &paths.youtube_po_provider_server_dir(),
                &final_tree,
            )?;
            let status = youtube_po_provider_install_status_fresh(paths);
            if status.installed {
                verify_published_directory_lineage(
                    &paths.node_runtime_dir(),
                    &node_directory_identity,
                    &node_tree_sha256,
                    canonical_provider_node_tree_sha256_hex,
                    "Node",
                )?;
                verify_published_directory_lineage(
                    &paths.youtube_po_provider_dir(),
                    &provider_directory_identity,
                    &provider_tree_sha256,
                    canonical_provider_application_tree_sha256_hex,
                    "provider",
                )?;
                let committed =
                    commit_provider_installed_identity(paths, &attempt_id, &stage_root)?;
                if !committed.committed {
                    return Err(EngineError::InstallFailed(
                        "provider identity commit did not reach its terminal DB state".to_string(),
                    ));
                }
                Ok(())
            } else {
                Err(EngineError::InstallFailed(
                    status
                        .readiness_error
                        .unwrap_or_else(|| "provider readiness failed after install".to_string()),
                ))
            }
        },
    );
    if let Err(error) = publish_result {
        clear_provider_node_modules_process_attestation(&paths.youtube_po_provider_server_dir());
        let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
        if !final_node.exists() && !final_provider.exists() {
            if let Err(cleanup_error) =
                abort_owned_provider_install_after_complete_rollback(paths, &attempt_id)
            {
                return Err(EngineError::InstallFailed(format!(
                    "provider publication failed: {error}; durable retry cleanup also failed: {cleanup_error}"
                )));
            }
        }
        return Err(error);
    }
    let status = youtube_po_provider_install_status_fresh(paths);
    let _ = std::fs::remove_file(provider_attempt_marker(&final_node));
    let _ = std::fs::remove_file(provider_attempt_marker(&final_provider));
    let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
    release_provider_install_owner(paths, &attempt_id)?;
    stage_guard.finish()?;
    if let Some(guard) = replacement_guard {
        guard.preserve_archive();
    }
    Ok(status)
}

#[cfg(not(windows))]
pub fn install_youtube_po_provider(_paths: &AppPaths) -> Result<YoutubePoProviderInstallStatus> {
    Err(EngineError::InstallFailed(
        "automatic YouTube PO provider install is only supported on Windows".to_string(),
    ))
}

pub fn request_youtube_po_provider_start(paths: &AppPaths) -> bool {
    static START_STATE: Mutex<YoutubePoProviderStartState> =
        Mutex::new(YoutubePoProviderStartState::Idle { retry_after: None });
    if !START_STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        .begin(std::time::Instant::now()) {
        return false;
    }
    let request = YoutubePoProviderStartRequest(&START_STATE);
    let paths = paths.clone();
    std::thread::Builder::new()
        .name("youtube-po-provider-start".to_string())
        .spawn(move || {
            let _request = request;
            if !youtube_po_provider_runtime_status(&paths).healthy {
                let _ = ensure_youtube_po_provider(&paths);
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::synthetic_provider_destination;

    fn provider_test_ownership_token() -> String {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    }

    #[test]
    fn fresh_offline_adoption_is_atomic_idempotent_and_carrier_independent() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_adoption_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let verified = synthetic_provider_destination(&paths);
        std::fs::write(
            provider_portable_attestation_path(&paths),
            br#"{"schema_version":1,"node_complete_tree_sha256":"FORGED","provider_complete_tree_sha256":"FORGED"}"#,
        )
        .unwrap();
        let independently_verified = authenticate_complete_provider_trees_against(
            &paths,
            &verified.node_tree_sha256,
            &verified.provider_tree_sha256,
        )
        .unwrap();
        commit_adopted_provider_identity(&paths, independently_verified.clone()).unwrap();
        commit_adopted_provider_identity(&paths, independently_verified.clone()).unwrap();
        let identity = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert!(!identity.lineage_attempt_id.is_empty());
        assert!(identity.commit_nonce.len() >= 32);
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM provider_install_lineage WHERE phase='committed'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        drop(conn);
        std::fs::write(
            paths.youtube_po_provider_dir().join("tampered_extra"),
            b"tampered",
        )
        .unwrap();
        assert!(authenticate_complete_provider_trees_against(
            &paths,
            &verified.node_tree_sha256,
            &verified.provider_tree_sha256,
        )
        .is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn authenticated_runtime_copy_rebinds_identity_without_accepting_changed_bytes() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_runtime_rebind_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let initial = synthetic_provider_destination(&paths);
        commit_adopted_provider_identity(&paths, initial.clone()).unwrap();
        let committed = load_provider_installed_identity(&paths).unwrap().unwrap();

        let old_node = paths.tools_dir().join("old_node_object");
        let old_provider = paths.tools_dir().join("old_provider_object");
        std::fs::rename(paths.node_runtime_dir(), &old_node).unwrap();
        std::fs::rename(paths.youtube_po_provider_dir(), &old_provider).unwrap();
        std::fs::create_dir_all(paths.node_runtime_dir()).unwrap();
        std::fs::create_dir_all(paths.youtube_po_provider_dir()).unwrap();
        std::fs::copy(
            old_node.join("node_fixture"),
            paths.node_runtime_dir().join("node_fixture"),
        )
        .unwrap();
        std::fs::copy(
            old_provider.join("provider_fixture"),
            paths.youtube_po_provider_dir().join("provider_fixture"),
        )
        .unwrap();

        let rebound = authenticate_complete_provider_trees_against(
            &paths,
            &initial.node_tree_sha256,
            &initial.provider_tree_sha256,
        )
        .unwrap();
        assert_ne!(
            rebound.node_directory_identity,
            committed.node_directory_identity
        );
        assert_ne!(
            rebound.provider_directory_identity,
            committed.provider_directory_identity
        );
        commit_adopted_provider_identity(&paths, rebound.clone()).unwrap();

        let selected = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(
            selected.node_directory_identity,
            rebound.node_directory_identity
        );
        assert_eq!(
            selected.provider_directory_identity,
            rebound.provider_directory_identity
        );
        assert_ne!(selected.lineage_attempt_id, committed.lineage_attempt_id);
        require_exact_committed_provider_identity_lineage(&paths, &selected).unwrap();
        authenticate_stored_managed_provider_identity_at(
            &paths,
            &selected,
            &paths.node_runtime_dir(),
            &paths.youtube_po_provider_dir(),
        )
        .unwrap();

        std::fs::write(
            paths.youtube_po_provider_dir().join("provider_fixture"),
            b"changed!",
        )
        .unwrap();
        assert!(authenticate_complete_provider_trees_against(
            &paths,
            &initial.node_tree_sha256,
            &initial.provider_tree_sha256,
        )
        .is_err());
        let after_tamper = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(after_tamper.lineage_attempt_id, selected.lineage_attempt_id);
        assert_eq!(after_tamper.commit_nonce, selected.commit_nonce);
        assert_eq!(
            after_tamper.node_directory_identity,
            selected.node_directory_identity
        );
        assert_eq!(
            after_tamper.provider_directory_identity,
            selected.provider_directory_identity
        );
        assert_eq!(after_tamper.node_tree_sha256, selected.node_tree_sha256);
        assert_eq!(
            after_tamper.provider_tree_sha256,
            selected.provider_tree_sha256
        );
        assert!(
            !provider_node_modules_integrity_receipt_path(&paths.youtube_po_provider_server_dir())
                .exists(),
            "failed tamper authentication must not publish an integrity receipt"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn governed_install_replacement_preserves_pin_n_and_commits_pin_n_plus_one() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_generation_replacement_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let mut old_identity = synthetic_provider_destination(&paths);
        old_identity.install_generation = "A".repeat(64);
        commit_adopted_provider_identity(&paths, old_identity.clone()).unwrap();
        let old_identity = load_provider_installed_identity(&paths).unwrap().unwrap();

        let attempt_id = uuid::Uuid::new_v4().to_string();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let token = provider_test_ownership_token();
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&token),
            &random_provider_authority_nonce(),
        )
        .unwrap();
        let replacement = prepare_governed_provider_replacement(&paths, &attempt_id)
            .unwrap()
            .expect("old managed finals must enter the governed archive");
        assert!(!paths.node_runtime_dir().exists());
        assert!(!paths.youtube_po_provider_dir().exists());

        let node_stage = stage_root.join("node");
        let provider_stage = stage_root.join("provider");
        std::fs::create_dir_all(&node_stage).unwrap();
        std::fs::create_dir_all(&provider_stage).unwrap();
        std::fs::write(node_stage.join("node_fixture"), b"node-n-plus-one").unwrap();
        std::fs::write(
            provider_stage.join("provider_fixture"),
            b"provider-n-plus-one",
        )
        .unwrap();
        write_provider_ownership_marker(&node_stage, &attempt_id, &token).unwrap();
        write_provider_ownership_marker(&provider_stage, &attempt_id, &token).unwrap();
        seal_provider_install_lineage(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&token),
            &provider_directory_identity(&node_stage).unwrap(),
            &provider_directory_identity(&provider_stage).unwrap(),
            &canonical_provider_node_tree_sha256_hex(&node_stage).unwrap(),
            &canonical_provider_application_tree_sha256_hex(&provider_stage).unwrap(),
        )
        .unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_publish_intent")
            .unwrap();
        std::fs::rename(&node_stage, paths.node_runtime_dir()).unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_published")
            .unwrap();
        persist_provider_install_lineage(
            &paths,
            &attempt_id,
            &stage_root,
            "provider_publish_intent",
        )
        .unwrap();
        std::fs::rename(&provider_stage, paths.youtube_po_provider_dir()).unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "provider_published")
            .unwrap();
        commit_provider_installed_identity(&paths, &attempt_id, &stage_root).unwrap();
        release_provider_install_owner(&paths, &attempt_id).unwrap();
        replacement.preserve_archive();

        let current = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(current.install_generation, provider_install_generation());
        assert_ne!(current.lineage_attempt_id, old_identity.lineage_attempt_id);
        let archive_root = managed_provider_replacement_archive_root(&paths, &attempt_id).unwrap();
        let archived_node = archive_root.join("node");
        let archived_provider = archive_root.join("provider");
        assert_eq!(
            provider_directory_identity(&archived_node).unwrap(),
            old_identity.node_directory_identity
        );
        assert_eq!(
            provider_directory_identity(&archived_provider).unwrap(),
            old_identity.provider_directory_identity
        );
        assert_eq!(
            canonical_provider_node_tree_sha256_hex(&archived_node).unwrap(),
            old_identity.node_tree_sha256
        );
        assert_eq!(
            canonical_provider_application_tree_sha256_hex(&archived_provider).unwrap(),
            old_identity.provider_tree_sha256
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn interrupted_governed_replacement_restores_authenticated_pin_n_without_data_loss() {
        let base = std::env::temp_dir().join(format!(
            "vv_grr_{}_{}",
            std::process::id(),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        let paths = AppPaths::new(base.clone());
        let mut old_identity = synthetic_provider_destination(&paths);
        old_identity.install_generation = "A".repeat(64);
        commit_adopted_provider_identity(&paths, old_identity.clone()).unwrap();
        let old_identity = load_provider_installed_identity(&paths).unwrap().unwrap();

        let attempt_id = uuid::Uuid::new_v4().to_string();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let token = provider_test_ownership_token();
        let token_digest = provider_ownership_token_digest(&token);
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &token_digest,
            &random_provider_authority_nonce(),
        )
        .unwrap();
        let replacement = prepare_governed_provider_replacement(&paths, &attempt_id)
            .unwrap()
            .expect("old managed finals must enter the governed archive");

        let node_stage = stage_root.join("node");
        let provider_stage = stage_root.join("provider");
        std::fs::create_dir_all(&node_stage).unwrap();
        std::fs::create_dir_all(&provider_stage).unwrap();
        std::fs::write(node_stage.join("node_fixture"), b"node-n-plus-one").unwrap();
        std::fs::write(
            provider_stage.join("provider_fixture"),
            b"provider-n-plus-one",
        )
        .unwrap();
        write_provider_ownership_marker(&node_stage, &attempt_id, &token).unwrap();
        write_provider_ownership_marker(&provider_stage, &attempt_id, &token).unwrap();
        seal_provider_install_lineage(
            &paths,
            &attempt_id,
            &stage_root,
            &token_digest,
            &provider_directory_identity(&node_stage).unwrap(),
            &provider_directory_identity(&provider_stage).unwrap(),
            &canonical_provider_node_tree_sha256_hex(&node_stage).unwrap(),
            &canonical_provider_application_tree_sha256_hex(&provider_stage).unwrap(),
        )
        .unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "prepared").unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_publish_intent")
            .unwrap();
        std::fs::rename(&node_stage, paths.node_runtime_dir()).unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_published")
            .unwrap();

        // Simulate process death: the in-process rollback guard never runs. Durable recovery
        // must roll the new attempt back and restore only the authenticated archived generation.
        std::mem::forget(replacement);
        reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| Ok(()),
            |_| Ok(()),
            |_, _| Ok(()),
            |_| false,
        )
        .unwrap();

        let restored = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(restored.lineage_attempt_id, old_identity.lineage_attempt_id);
        assert_eq!(restored.commit_nonce, old_identity.commit_nonce);
        assert_eq!(restored.install_generation, old_identity.install_generation);
        assert_eq!(
            restored.node_directory_identity,
            old_identity.node_directory_identity
        );
        assert_eq!(
            restored.provider_directory_identity,
            old_identity.provider_directory_identity
        );
        assert_eq!(restored.node_tree_sha256, old_identity.node_tree_sha256);
        assert_eq!(
            restored.provider_tree_sha256,
            old_identity.provider_tree_sha256
        );
        authenticate_stored_managed_provider_identity_at(
            &paths,
            &restored,
            &paths.node_runtime_dir(),
            &paths.youtube_po_provider_dir(),
        )
        .unwrap();
        assert!(!stage_root.exists());
        assert!(
            !managed_provider_replacement_archive_root(&paths, &attempt_id)
                .unwrap()
                .exists()
        );
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM provider_install_owner WHERE attempt_id=?1",
                rusqlite::params![attempt_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn dead_prepared_owner_before_replacement_preserves_authenticated_installed_generation() {
        let base = std::env::temp_dir().join(format!(
            "vv_pre_replace_{}_{}",
            std::process::id(),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        let paths = AppPaths::new(base.clone());
        let mut old_identity = synthetic_provider_destination(&paths);
        old_identity.install_generation = "A".repeat(64);
        commit_adopted_provider_identity(&paths, old_identity).unwrap();
        let installed_before = load_provider_installed_identity(&paths).unwrap().unwrap();

        let attempt_id = uuid::Uuid::new_v4().to_string();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let token = provider_test_ownership_token();
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&token),
            &random_provider_authority_nonce(),
        )
        .unwrap();

        reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| panic!("the previously installed Node tree is authenticated by its identity"),
            |_| panic!("the previously installed provider tree is authenticated by its identity"),
            |_, _| panic!("the replacement attempt was never committed"),
            |_| false,
        )
        .unwrap();

        let installed_after = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(
            installed_after.lineage_attempt_id,
            installed_before.lineage_attempt_id
        );
        assert_eq!(installed_after.commit_nonce, installed_before.commit_nonce);
        authenticate_stored_managed_provider_identity_at(
            &paths,
            &installed_after,
            &paths.node_runtime_dir(),
            &paths.youtube_po_provider_dir(),
        )
        .unwrap();
        assert!(!stage_root.exists());
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM provider_install_owner WHERE attempt_id=?1",
                rusqlite::params![attempt_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM provider_install_lineage WHERE attempt_id=?1",
                rusqlite::params![attempt_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(base);
    }

    fn seed_v47_unbound_provider_identity(
        paths: &AppPaths,
        identity: &ProviderInstalledIdentity,
        node_tree_override: Option<&str>,
    ) {
        paths.ensure_dirs().unwrap();
        let conn = rusqlite::Connection::open(paths.db_dir().join("app.sqlite")).unwrap();
        for step in crate::db::MIGRATION_STEPS.iter().take_while(|step| step.version <= 47) {
            let tx = conn.unchecked_transaction().unwrap();
            (step.apply)(&tx).unwrap();
            tx.pragma_update(None, "user_version", step.version).unwrap();
            tx.execute("INSERT INTO meta(key,value) VALUES('schema_version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [step.version.to_string()]).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(crate::db::schema_user_version(&conn).unwrap(), 47);
        conn.execute(
            "INSERT INTO provider_install_lineage(attempt_id,stage_root,phase,updated_at_ms,node_directory_identity,provider_directory_identity,node_tree_sha256,provider_tree_sha256)
             VALUES('v47_fixture','v47_fixture','committed',1,?1,?2,?3,?4)",
            rusqlite::params![identity.node_directory_identity,identity.provider_directory_identity,node_tree_override.unwrap_or(&identity.node_tree_sha256),identity.provider_tree_sha256],
        ).unwrap();
        conn.execute(
            "INSERT INTO provider_installed_identity(
               singleton,install_generation,node_directory_identity,provider_directory_identity,
               node_tree_sha256,provider_tree_sha256,committed_at_ms
             ) VALUES(1,?1,?2,?3,?4,?5,1)",
            rusqlite::params![
                identity.install_generation,
                identity.node_directory_identity,
                identity.provider_directory_identity,
                node_tree_override.unwrap_or(&identity.node_tree_sha256),
                identity.provider_tree_sha256,
            ],
        )
        .unwrap();
        conn.execute("DELETE FROM provider_install_lineage WHERE attempt_id='v47_fixture'", []).unwrap();

    }

    #[test]
    fn v47_unbound_identity_binds_only_to_exact_authenticated_destination() {
        for mismatch in [false, true] {
            let base = std::env::temp_dir().join(format!(
                "voxvulgi_provider_v47_adoption_{}_{}_{}",
                mismatch,
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let paths = AppPaths::new(base.clone());
            let verified = synthetic_provider_destination(&paths);
            seed_v47_unbound_provider_identity(
                &paths,
                &verified,
                mismatch.then_some("BAD_LEGACY_ROOT"),
            );
            assert!(
                authenticate_authoritative_installed_provider_identity(&paths, None).is_err(),
                "a parseable v47 row must never be accepted before transactional binding"
            );
            let result = commit_adopted_provider_identity(&paths, verified);
            assert_eq!(result.is_err(), mismatch, "adoption result: {result:?}");
            let identity = load_provider_installed_identity(&paths).unwrap().unwrap();
            assert_eq!(identity.lineage_attempt_id.is_empty(), mismatch);
            assert_eq!(identity.commit_nonce.is_empty(), mismatch);
            if !mismatch {
                require_exact_committed_provider_identity_lineage(&paths, &identity).unwrap();
            }
            let _ = std::fs::remove_dir_all(base);
        }
    }

    fn seed_provider_published_lineage(
        paths: &AppPaths,
        verified: &ProviderInstalledIdentity,
    ) -> (String, PathBuf) {
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let token = provider_test_ownership_token();
        let token_digest = provider_ownership_token_digest(&token);
        let nonce = random_provider_authority_nonce();
        claim_provider_install_owner(paths, &attempt_id, &stage_root, &token_digest, &nonce)
            .unwrap();
        seal_provider_install_lineage(
            paths,
            &attempt_id,
            &stage_root,
            &token_digest,
            &verified.node_directory_identity,
            &verified.provider_directory_identity,
            &verified.node_tree_sha256,
            &verified.provider_tree_sha256,
        )
        .unwrap();
        persist_provider_install_lineage(paths, &attempt_id, &stage_root, "prepared").unwrap();
        for phase in [
            "node_publish_intent",
            "node_published",
            "provider_publish_intent",
            "provider_published",
        ] {
            persist_provider_install_lineage(paths, &attempt_id, &stage_root, phase).unwrap();
        }
        (attempt_id, stage_root)
    }

    #[test]
    fn postcommit_receipt_failure_retains_finals_and_authoritative_identity() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_receipt_commit_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let verified = synthetic_provider_destination(&paths);
        let (attempt_id, stage_root) = seed_provider_published_lineage(&paths, &verified);
        let outcome = commit_provider_installed_identity_with_receipt(
            &paths,
            &attempt_id,
            &stage_root,
            |_paths, _attempt, _root| {
                Err(EngineError::InstallFailed(
                    "injected postcommit receipt failure".to_string(),
                ))
            },
        )
        .unwrap();
        assert_eq!(
            outcome,
            ProviderIdentityCommitOutcome {
                committed: true,
                receipt_written: false,
            }
        );
        assert!(paths.node_runtime_dir().exists());
        assert!(paths.youtube_po_provider_dir().exists());
        let identity = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!(identity.lineage_attempt_id, attempt_id);
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT phase FROM provider_install_lineage WHERE attempt_id=?1",
                [&attempt_id],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
            "committed"
        );
        drop(conn);
        release_provider_install_owner(&paths, &attempt_id).unwrap();
        std::fs::write(provider_install_attempt_receipt_path(&paths), b"malformed").unwrap();
        reconcile_interrupted_provider_install(&paths).unwrap();
        assert!(!provider_install_attempt_receipt_path(&paths).exists());
        assert!(load_provider_installed_identity(&paths).unwrap().is_some());
        assert!(paths.node_runtime_dir().exists());
        assert!(paths.youtube_po_provider_dir().exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn prepublication_failures_release_durable_owner_for_same_process_retry() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_prepublication_retry_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        for boundary in ["download", "extract", "npm", "audit", "seal"] {
            let attempt_id = uuid::Uuid::new_v4().to_string();
            let stage_root = paths
                .tools_dir()
                .join(format!("youtube_po_provider_stage_{attempt_id}"));
            let token = provider_test_ownership_token();
            let nonce = random_provider_authority_nonce();
            claim_provider_install_owner(
                &paths,
                &attempt_id,
                &stage_root,
                &provider_ownership_token_digest(&token),
                &nonce,
            )
            .unwrap();
            std::fs::create_dir_all(&stage_root).unwrap();
            std::fs::write(stage_root.join(format!("{boundary}_partial")), boundary).unwrap();
            drop(ProviderInstallOperationGuard::new(&paths, &attempt_id));
            let conn = crate::db::open(&paths).unwrap();
            crate::db::migrate(&conn).unwrap();
            assert_eq!(
                conn.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| row
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "owner leaked after {boundary}"
            );
            assert_eq!(
                conn.query_row("SELECT COUNT(*) FROM provider_install_lineage", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
                0,
                "lineage leaked after {boundary}"
            );
            drop(conn);
            assert!(!stage_root.exists(), "stage leaked after {boundary}");
        }
        let retry_id = uuid::Uuid::new_v4().to_string();
        let retry_stage = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{retry_id}"));
        let retry_token = provider_test_ownership_token();
        claim_provider_install_owner(
            &paths,
            &retry_id,
            &retry_stage,
            &provider_ownership_token_digest(&retry_token),
            &random_provider_authority_nonce(),
        )
        .unwrap();
        abort_prepublication_provider_install(&paths, &retry_id).unwrap();
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn every_publication_persistence_failure_releases_owner_for_same_process_retry() {
        for boundary in [
            "node_publish_intent",
            "node_published",
            "provider_publish_intent",
            "provider_published",
        ] {
            let base = std::env::temp_dir().join(format!(
                "vv_cb_{}_{}",
                std::process::id(),
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ));
            let paths = AppPaths::new(base.clone());
            let (attempt_id, _token, stage_root) = seed_provider_recovery_phase(&paths, "prepared");
            let node_stage = stage_root.join("node");
            let provider_stage = stage_root.join("provider");
            let final_node = paths.node_runtime_dir();
            let final_provider = paths.youtube_po_provider_dir();
            let mut operation_guard = ProviderInstallOperationGuard::new(&paths, &attempt_id);

            if boundary == "node_publish_intent" {
                let result = enter_durable_provider_publication(&mut operation_guard, || {
                    Err(EngineError::InstallFailed(
                        "injected node_publish_intent persistence failure".to_string(),
                    ))
                });
                assert!(result.is_err());
                drop(operation_guard);
            } else {
                enter_durable_provider_publication(&mut operation_guard, || {
                    persist_provider_install_lineage(
                        &paths,
                        &attempt_id,
                        &stage_root,
                        "node_publish_intent",
                    )
                })
                .unwrap();
                let result = publish_provider_pair_with_checks(
                    &node_stage,
                    &provider_stage,
                    &final_node,
                    &final_provider,
                    || Ok(()),
                    || {
                        if boundary == "node_published" {
                            return Err(EngineError::InstallFailed(
                                "injected node_published persistence failure".to_string(),
                            ));
                        }
                        persist_provider_install_lineage(
                            &paths,
                            &attempt_id,
                            &stage_root,
                            "node_published",
                        )?;
                        if boundary == "provider_publish_intent" {
                            return Err(EngineError::InstallFailed(
                                "injected provider_publish_intent persistence failure".to_string(),
                            ));
                        }
                        persist_provider_install_lineage(
                            &paths,
                            &attempt_id,
                            &stage_root,
                            "provider_publish_intent",
                        )
                    },
                    || {
                        Err(EngineError::InstallFailed(
                            "injected provider_published persistence failure".to_string(),
                        ))
                    },
                );
                assert!(result.is_err());
                assert!(!final_node.exists() && !final_provider.exists());
                abort_owned_provider_install_after_complete_rollback(&paths, &attempt_id).unwrap();
                drop(operation_guard);
            }

            let conn = crate::db::open(&paths).unwrap();
            crate::db::migrate(&conn).unwrap();
            let owner_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| {
                    row.get(0)
                })
                .unwrap();
            let lineage_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM provider_install_lineage", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(owner_count, 0, "owner leaked at {boundary}");
            assert_eq!(lineage_count, 0, "lineage leaked at {boundary}");
            drop(conn);

            let retry_id = uuid::Uuid::new_v4().to_string();
            let retry_stage = paths
                .tools_dir()
                .join(format!("youtube_po_provider_stage_{retry_id}"));
            claim_provider_install_owner(
                &paths,
                &retry_id,
                &retry_stage,
                &provider_ownership_token_digest(&provider_test_ownership_token()),
                &random_provider_authority_nonce(),
            )
            .unwrap();
            abort_prepublication_provider_install(&paths, &retry_id).unwrap();
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[cfg(windows)]
    #[test]
    fn locked_orphan_receipt_never_blocks_and_is_removed_after_restart_retry() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};

        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_locked_receipt_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let verified = synthetic_provider_destination(&paths);
        commit_adopted_provider_identity(&paths, verified).unwrap();
        let receipt = provider_install_attempt_receipt_path(&paths);
        std::fs::write(&receipt, b"orphan").unwrap();
        let wide = receipt
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        reconcile_interrupted_provider_install(&paths).unwrap();
        assert!(
            receipt.exists(),
            "locked audit receipt should be left for retry"
        );
        unsafe {
            let _ = CloseHandle(handle);
        }
        reconcile_interrupted_provider_install(&paths).unwrap();
        assert!(
            !receipt.exists(),
            "fresh retry should remove orphan receipt"
        );
        assert!(load_provider_installed_identity(&paths).unwrap().is_some());
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    fn derive_fresh_pinned_provider_complete_roots_when_requested() {
        if std::env::var_os("VOXVULGI_DERIVE_PROVIDER_COMPLETE_ROOTS").is_none() {
            return;
        }
        let base = std::env::temp_dir().join(format!(
            "vv_roots_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let paths = AppPaths::new(base.clone());
        let status = install_youtube_po_provider(&paths).expect("fresh pinned provider install");
        assert!(status.installed && status.security_audit_passed);
        let node_root = canonical_provider_node_tree_sha256_hex(&paths.node_runtime_dir())
            .expect("complete Node root");
        let provider_root =
            canonical_provider_application_tree_sha256_hex(&paths.youtube_po_provider_dir())
                .expect("complete provider root");
        eprintln!("PINNED_PROVIDER_NODE_COMPLETE_ROOT={node_root}");
        eprintln!("PINNED_PROVIDER_APPLICATION_COMPLETE_ROOT={provider_root}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn stale_node_published_receipt_recovers_only_attempt_owned_payload() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_recovery_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let ownership_token = provider_test_ownership_token();
        let commit_nonce = random_provider_authority_nonce();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let node_stage = stage_root.join("node");
        let provider_stage = stage_root.join("provider");
        std::fs::create_dir_all(&node_stage).unwrap();
        std::fs::create_dir_all(&provider_stage).unwrap();
        std::fs::write(node_stage.join("node_fixture"), b"node").unwrap();
        std::fs::write(provider_stage.join("provider_fixture"), b"provider").unwrap();
        write_provider_ownership_marker(&node_stage, &attempt_id, &ownership_token).unwrap();
        write_provider_ownership_marker(&provider_stage, &attempt_id, &ownership_token).unwrap();
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&ownership_token),
            &commit_nonce,
        )
        .unwrap();
        seal_provider_install_lineage(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&ownership_token),
            &provider_directory_identity(&node_stage).unwrap(),
            &provider_directory_identity(&provider_stage).unwrap(),
            &canonical_provider_node_tree_sha256_hex(&node_stage).unwrap(),
            &canonical_provider_application_tree_sha256_hex(&provider_stage).unwrap(),
        )
        .unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "prepared").unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_publish_intent")
            .unwrap();
        std::fs::create_dir_all(paths.node_runtime_dir().parent().unwrap()).unwrap();
        std::fs::rename(&node_stage, paths.node_runtime_dir()).unwrap();
        persist_provider_install_lineage(&paths, &attempt_id, &stage_root, "node_published")
            .unwrap();

        reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| Ok(()),
            |_| Ok(()),
            |_, _| Ok(()),
            |_| false,
        )
        .unwrap();
        assert!(!paths.node_runtime_dir().exists());
        assert!(!paths.youtube_po_provider_dir().exists());
        assert!(!stage_root.exists());
        assert!(!provider_install_attempt_receipt_path(&paths).exists());
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        let owners: i64 = conn
            .query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(owners, 0, "stale owner must be released by recovery");
        drop(conn);
        let _ = std::fs::remove_dir_all(base);
    }

    fn seed_provider_recovery_phase(paths: &AppPaths, phase: &str) -> (String, String, PathBuf) {
        paths.ensure_dirs().unwrap();
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let ownership_token = provider_test_ownership_token();
        let commit_nonce = random_provider_authority_nonce();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let node_stage = stage_root.join("node");
        let provider_stage = stage_root.join("provider");
        std::fs::create_dir_all(&node_stage).unwrap();
        std::fs::create_dir_all(&provider_stage).unwrap();
        std::fs::write(node_stage.join("node_fixture"), b"node").unwrap();
        std::fs::write(provider_stage.join("provider_fixture"), b"provider").unwrap();
        write_provider_ownership_marker(&node_stage, &attempt_id, &ownership_token).unwrap();
        write_provider_ownership_marker(&provider_stage, &attempt_id, &ownership_token).unwrap();
        claim_provider_install_owner(
            paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&ownership_token),
            &commit_nonce,
        )
        .unwrap();
        seal_provider_install_lineage(
            paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&ownership_token),
            &provider_directory_identity(&node_stage).unwrap(),
            &provider_directory_identity(&provider_stage).unwrap(),
            &canonical_provider_node_tree_sha256_hex(&node_stage).unwrap(),
            &canonical_provider_application_tree_sha256_hex(&provider_stage).unwrap(),
        )
        .unwrap();

        if phase != "prepared" {
            persist_provider_install_lineage(paths, &attempt_id, &stage_root, "prepared").unwrap();
            persist_provider_install_lineage(
                paths,
                &attempt_id,
                &stage_root,
                "node_publish_intent",
            )
            .unwrap();
            std::fs::create_dir_all(paths.node_runtime_dir().parent().unwrap()).unwrap();
            std::fs::rename(&node_stage, paths.node_runtime_dir()).unwrap();
            if phase != "node_publish_intent" {
                persist_provider_install_lineage(paths, &attempt_id, &stage_root, "node_published")
                    .unwrap();
                if phase != "node_published" {
                    persist_provider_install_lineage(
                        paths,
                        &attempt_id,
                        &stage_root,
                        "provider_publish_intent",
                    )
                    .unwrap();
                    std::fs::rename(&provider_stage, paths.youtube_po_provider_dir()).unwrap();
                    if phase != "provider_publish_intent" {
                        persist_provider_install_lineage(
                            paths,
                            &attempt_id,
                            &stage_root,
                            "provider_published",
                        )
                        .unwrap();
                        if phase == "committed" {
                            commit_provider_installed_identity(paths, &attempt_id, &stage_root)
                                .unwrap();
                        }
                    }
                }
            }
        }
        (attempt_id, ownership_token, stage_root)
    }

    #[test]
    fn copied_valid_marker_and_bytes_in_authorized_phase_preserve_both_objects() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_copied_identity_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let (_attempt_id, _ownership_token, stage_root) =
            seed_provider_recovery_phase(&paths, "node_published");
        let published = paths.node_runtime_dir();
        let original = paths.tools_dir().join("original_node_object");
        std::fs::rename(&published, &original).unwrap();
        std::fs::create_dir_all(&published).unwrap();
        for entry in std::fs::read_dir(&original).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file());
            std::fs::copy(entry.path(), published.join(entry.file_name())).unwrap();
        }
        assert_eq!(
            canonical_provider_node_tree_sha256_hex(&published).unwrap(),
            canonical_provider_node_tree_sha256_hex(&original).unwrap()
        );
        assert!(reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| Ok(()),
            |_| Ok(()),
            |_, _| Ok(()),
            |_| false,
        )
        .is_err());
        assert!(
            published.exists(),
            "copied final must be preserved on ambiguity"
        );
        assert!(
            original.exists(),
            "original sealed object must remain preserved"
        );
        assert!(
            stage_root.exists(),
            "recovery evidence must remain available"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn live_owner_identity_refuses_recovery_before_any_cleanup() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_live_owner_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let (_attempt_id, _ownership_token, stage_root) =
            seed_provider_recovery_phase(&paths, "prepared");
        assert!(reconcile_interrupted_provider_install(&paths).is_err());
        assert!(stage_root.exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn provider_published_lineage_is_never_verifiable_or_launchable() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_uncommitted_launch_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let (_attempt_id, _ownership_token, _stage_root) =
            seed_provider_recovery_phase(&paths, "provider_published");
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        conn.execute(
            "UPDATE provider_install_owner SET owner_pid=0,owner_process_identity='dead-process' WHERE singleton=1",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(verify_youtube_po_provider_node_modules(&paths).is_err());
        assert!(ensure_youtube_po_provider(&paths).is_err());
        assert!(
            provider_node_modules_process_attestation(&paths.youtube_po_provider_server_dir())
                .is_none()
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn provider_recovery_phase_matrix_only_rolls_back_phase_authorized_valid_payloads() {
        for (phase, expected_node_checks, expected_provider_checks, expected_committed_checks) in [
            ("prepared", 0, 0, 0),
            ("node_publish_intent", 1, 0, 0),
            ("node_published", 1, 0, 0),
            ("provider_publish_intent", 1, 1, 0),
            ("provider_published", 1, 1, 0),
            ("committed", 0, 0, 1),
        ] {
            let base = std::env::temp_dir().join(format!(
                "vv_ppm_{}_{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let paths = AppPaths::new(base.clone());
            let (_attempt_id, _ownership_token, stage_root) =
                seed_provider_recovery_phase(&paths, phase);
            let node_checks = std::cell::Cell::new(0);
            let provider_checks = std::cell::Cell::new(0);
            let committed_checks = std::cell::Cell::new(0);
            reconcile_interrupted_provider_install_with_checks(
                &paths,
                |_| {
                    node_checks.set(node_checks.get() + 1);
                    Ok(())
                },
                |_| {
                    provider_checks.set(provider_checks.get() + 1);
                    Ok(())
                },
                |_, _| {
                    committed_checks.set(committed_checks.get() + 1);
                    Ok(())
                },
                |_| false,
            )
            .unwrap_or_else(|error| panic!("phase={phase}: {error}"));
            assert_eq!(node_checks.get(), expected_node_checks, "phase={phase}");
            assert_eq!(
                provider_checks.get(),
                expected_provider_checks,
                "phase={phase}"
            );
            assert_eq!(
                committed_checks.get(),
                expected_committed_checks,
                "phase={phase}"
            );
            assert_eq!(
                paths.node_runtime_dir().exists(),
                phase == "committed",
                "phase={phase}"
            );
            assert_eq!(
                paths.youtube_po_provider_dir().exists(),
                phase == "committed",
                "phase={phase}"
            );
            assert!(!stage_root.exists(), "phase={phase}");
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn committed_recovery_authenticates_finals_before_owner_release() {
        for mutation in ["valid", "tampered", "missing"] {
            let base = std::env::temp_dir().join(format!(
                "vv_pcr_{}_{}_{}",
                &mutation[..1],
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let paths = AppPaths::new(base.clone());
            let (_attempt_id, _token, _stage_root) =
                seed_provider_recovery_phase(&paths, "committed");
            if mutation == "tampered" {
                std::fs::write(paths.node_runtime_dir().join("node_fixture"), b"changed").unwrap();
            } else if mutation == "missing" {
                std::fs::remove_dir_all(paths.youtube_po_provider_dir()).unwrap();
            }
            let result = reconcile_interrupted_provider_install_with_checks(
                &paths,
                |_| Ok(()),
                |_| Ok(()),
                |paths, lineage| {
                    verify_published_directory_lineage(
                        &paths.node_runtime_dir(),
                        &lineage.node_directory_identity,
                        &lineage.node_tree_sha256,
                        canonical_provider_node_tree_sha256_hex,
                        "Node",
                    )?;
                    verify_published_directory_lineage(
                        &paths.youtube_po_provider_dir(),
                        &lineage.provider_directory_identity,
                        &lineage.provider_tree_sha256,
                        canonical_provider_application_tree_sha256_hex,
                        "provider",
                    )
                },
                |_| false,
            );
            assert_eq!(result.is_err(), mutation != "valid", "mutation={mutation}");
            let conn = crate::db::open(&paths).unwrap();
            crate::db::migrate(&conn).unwrap();
            let owners = conn
                .query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            assert_eq!(
                owners,
                i64::from(mutation != "valid"),
                "mutation={mutation}"
            );
            assert!(load_provider_installed_identity(&paths).unwrap().is_some());
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn prepared_lineage_with_copied_markers_preserves_prior_installed_payloads() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_prepared_preserve_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let (attempt_id, ownership_token, stage_root) =
            seed_provider_recovery_phase(&paths, "prepared");
        for final_dir in [paths.node_runtime_dir(), paths.youtube_po_provider_dir()] {
            std::fs::create_dir_all(&final_dir).unwrap();
            write_provider_ownership_marker(&final_dir, &attempt_id, &ownership_token).unwrap();
            std::fs::write(final_dir.join("prior_payload"), b"preserve-me").unwrap();
        }
        assert!(reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| panic!("prepared phase must not authenticate Node final"),
            |_| panic!("prepared phase must not authenticate provider final"),
            |_, _| panic!("prepared phase is not committed"),
            |_| false,
        )
        .is_err());
        assert!(paths.node_runtime_dir().join("prior_payload").exists());
        assert!(paths
            .youtube_po_provider_dir()
            .join("prior_payload")
            .exists());
        assert!(
            stage_root.exists(),
            "ambiguous recovery must retain staging evidence"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn node_phase_never_rolls_back_or_deletes_a_provider_final() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_node_phase_preserve_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        let (attempt_id, ownership_token, stage_root) =
            seed_provider_recovery_phase(&paths, "node_published");
        let provider_final = paths.youtube_po_provider_dir();
        std::fs::create_dir_all(&provider_final).unwrap();
        write_provider_ownership_marker(&provider_final, &attempt_id, &ownership_token).unwrap();
        std::fs::write(provider_final.join("prior_payload"), b"preserve-me").unwrap();
        assert!(reconcile_interrupted_provider_install_with_checks(
            &paths,
            |_| Ok(()),
            |_| panic!("node phase must reject provider before authentication"),
            |_, _| panic!("node phase is not committed"),
            |_| false,
        )
        .is_err());
        assert!(paths.node_runtime_dir().exists());
        assert!(provider_final.join("prior_payload").exists());
        assert!(stage_root.exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn forged_marker_and_committed_non_node_tamper_preserve_all_final_payloads() {
        for (phase, committed_tamper) in [
            ("node_publish_intent", false),
            ("node_published", false),
            ("provider_publish_intent", false),
            ("provider_published", false),
            ("committed", true),
        ] {
            let base = std::env::temp_dir().join(format!(
                "vv_fpf_{phase}_{}_{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let paths = AppPaths::new(base.clone());
            let (_attempt_id, _ownership_token, stage_root) =
                seed_provider_recovery_phase(&paths, phase);
            if !committed_tamper {
                let forged = if phase.starts_with("provider") {
                    paths.youtube_po_provider_dir()
                } else {
                    paths.node_runtime_dir()
                };
                std::fs::write(provider_attempt_marker(&forged), "copied-wrong-attempt").unwrap();
            }
            let result = reconcile_interrupted_provider_install_with_checks(
                &paths,
                |_| Ok(()),
                |_| Ok(()),
                |_, _| {
                    Err(EngineError::InstallFailed(
                        "simulated plugin/server tamper".to_string(),
                    ))
                },
                |_| false,
            );
            assert!(result.is_err(), "phase={phase}");
            if phase != "prepared" {
                assert!(paths.node_runtime_dir().exists(), "phase={phase}");
            }
            if phase.starts_with("provider") || phase == "committed" {
                assert!(paths.youtube_po_provider_dir().exists(), "phase={phase}");
            }
            assert!(stage_root.exists(), "phase={phase}");
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn provider_install_owner_is_singleton_across_independent_connections() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_owner_race_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        crate::db::ensure_schema(&paths).unwrap();
        let attempts = [
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        ];
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let mut joins = Vec::new();
        for attempt_id in attempts.clone() {
            let paths = paths.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            let ownership_token = provider_test_ownership_token();
            let commit_nonce = random_provider_authority_nonce();
            joins.push(std::thread::spawn(move || {
                let stage_root = paths
                    .tools_dir()
                    .join(format!("youtube_po_provider_stage_{attempt_id}"));
                barrier.wait();
                claim_provider_install_owner(
                    &paths,
                    &attempt_id,
                    &stage_root,
                    &provider_ownership_token_digest(&ownership_token),
                    &commit_nonce,
                )
                .map(|_| attempt_id)
            }));
        }
        barrier.wait();
        let results = joins
            .into_iter()
            .map(|join| join.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        let owner_and_lineage: (i64, i64) = (
            conn.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| {
                row.get(0)
            })
            .unwrap(),
            conn.query_row("SELECT COUNT(*) FROM provider_install_lineage", [], |row| {
                row.get(0)
            })
            .unwrap(),
        );
        assert_eq!(owner_and_lineage, (1, 1));
        drop(conn);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn provider_install_owner_child_process_probe() {
        let Some(base) = std::env::var_os("VOXVULGI_PROVIDER_OWNER_PROBE_ROOT").map(PathBuf::from)
        else {
            return;
        };
        let attempt_id =
            std::env::var("VOXVULGI_PROVIDER_OWNER_PROBE_ATTEMPT").expect("child attempt id");
        let ownership_token =
            std::env::var("VOXVULGI_PROVIDER_OWNER_PROBE_TOKEN").expect("child ownership token");
        let commit_nonce =
            std::env::var("VOXVULGI_PROVIDER_OWNER_PROBE_NONCE").expect("child commit nonce");
        let paths = AppPaths::new(base);
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        if claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &provider_ownership_token_digest(&ownership_token),
            &commit_nonce,
        )
        .is_err()
        {
            // This helper runs only in a spawned test process. Exit distinctly without a panic
            // so the parent can assert that exactly one cross-process claimant was rejected.
            std::process::exit(42);
        }
    }

    #[test]
    fn provider_install_owner_rejects_a_second_process_attempt() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_owner_process_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        crate::db::ensure_schema(&paths).unwrap();
        let test_exe = std::env::current_exe().expect("current Rust test executable");
        let mut children = Vec::new();
        for _ in 0..2 {
            let attempt_id = uuid::Uuid::new_v4().to_string();
            let ownership_token = provider_test_ownership_token();
            let commit_nonce = random_provider_authority_nonce();
            children.push(
                std::process::Command::new(&test_exe)
                    .args([
                        "--exact",
                        "tools::sqlite::tests::provider_install_owner_child_process_probe",
                    ])
                    .env("VOXVULGI_PROVIDER_OWNER_PROBE_ROOT", &base)
                    .env("VOXVULGI_PROVIDER_OWNER_PROBE_ATTEMPT", attempt_id)
                    .env("VOXVULGI_PROVIDER_OWNER_PROBE_TOKEN", ownership_token)
                    .env("VOXVULGI_PROVIDER_OWNER_PROBE_NONCE", commit_nonce)
                    .spawn()
                    .expect("spawn independent provider owner claimant"),
            );
        }
        let statuses = children
            .into_iter()
            .map(|mut child| child.wait().expect("provider claimant exit"))
            .collect::<Vec<_>>();
        assert_eq!(statuses.iter().filter(|status| status.success()).count(), 1);
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM provider_install_lineage", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            1
        );
        let stored_nonces = conn
            .query_row(
                "SELECT owner.commit_nonce,lineage.commit_nonce
                 FROM provider_install_owner owner
                 JOIN provider_install_lineage lineage ON lineage.attempt_id=owner.attempt_id
                 WHERE owner.singleton=1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap();
        assert!(stored_nonces.0.len() >= 32);
        assert_eq!(stored_nonces.0, stored_nonces.1);
        drop(conn);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn provider_install_owner_same_attempt_claim_is_idempotent() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_owner_idempotent_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let ownership_token = provider_test_ownership_token();
        let stage_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{attempt_id}"));
        let token_digest = provider_ownership_token_digest(&ownership_token);
        let commit_nonce = random_provider_authority_nonce();
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &token_digest,
            &commit_nonce,
        )
        .unwrap();
        claim_provider_install_owner(
            &paths,
            &attempt_id,
            &stage_root,
            &token_digest,
            &commit_nonce,
        )
        .unwrap();
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM provider_install_owner", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM provider_install_lineage", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            1
        );
        let stored_nonces = conn
            .query_row(
                "SELECT owner.commit_nonce,lineage.commit_nonce
                 FROM provider_install_owner owner
                 JOIN provider_install_lineage lineage ON lineage.attempt_id=owner.attempt_id
                 WHERE owner.singleton=1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap();
        assert!(stored_nonces.0.len() >= 32);
        assert_eq!(stored_nonces.0, commit_nonce);
        assert_eq!(stored_nonces.1, commit_nonce);
        drop(conn);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn provider_recovery_rejects_traversal_and_receipt_only_forged_markers() {
        let base = std::env::temp_dir().join(format!(
            "voxvulgi_provider_recovery_forgery_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let paths = AppPaths::new(base.clone());
        paths.ensure_dirs().unwrap();
        let conn = crate::db::open(&paths).unwrap();
        crate::db::migrate(&conn).unwrap();
        drop(conn);
        let traversal_id = format!("{}\\..\\..\\outside", uuid::Uuid::new_v4());
        let traversal_root = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{traversal_id}"));
        assert!(validated_provider_stage_root(&paths, &traversal_id, &traversal_root).is_err());

        let forged_id = uuid::Uuid::new_v4().to_string();
        let forged_stage = paths
            .tools_dir()
            .join(format!("youtube_po_provider_stage_{forged_id}"));
        std::fs::create_dir_all(paths.node_runtime_dir()).unwrap();
        std::fs::create_dir_all(paths.youtube_po_provider_dir()).unwrap();
        std::fs::write(
            provider_attempt_marker(&paths.node_runtime_dir()),
            &forged_id,
        )
        .unwrap();
        std::fs::write(
            provider_attempt_marker(&paths.youtube_po_provider_dir()),
            &forged_id,
        )
        .unwrap();
        write_provider_install_attempt_receipt(
            &paths,
            &forged_id,
            &forged_stage,
            "provider_published",
        )
        .unwrap();
        assert!(reconcile_interrupted_provider_install(&paths).is_ok());
        assert!(
            !provider_install_attempt_receipt_path(&paths).exists(),
            "a receipt without trusted lineage is only an orphan carrier"
        );
        assert!(paths.node_runtime_dir().exists());
        assert!(paths.youtube_po_provider_dir().exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "WP-0299 exact pinned provider executable install proof"]
    fn exact_pinned_provider_install_is_audited_built_and_runnable() {
        let root = std::env::var_os("VOXVULGI_PROVIDER_INSTALL_PROBE_ROOT")
            .map(PathBuf::from)
            .expect("set VOXVULGI_PROVIDER_INSTALL_PROBE_ROOT to an empty disposable path");
        assert!(!root.exists(), "probe root must be fresh");
        let paths = AppPaths::new(root.clone());
        let status = install_youtube_po_provider(&paths).expect("exact provider install");
        assert!(status.installed);
        assert!(status.security_audit_passed);
        assert_eq!(status.node_version.as_deref(), Some("v24.19.0"));
        assert_eq!(status.npm_version.as_deref(), Some("11.17.0"));
        assert_eq!(status.provider_version, "1.3.1");
        eprintln!(
            "provider_server_entrypoint_sha256={}",
            status
                .server_entrypoint_sha256_hex
                .as_deref()
                .expect("built entrypoint hash")
        );
        let runtime = ensure_youtube_po_provider(&paths).expect("localhost provider runtime");
        assert!(runtime.healthy);
        assert!(!paths
            .youtube_po_provider_server_dir()
            .join("tsconfig.tsbuildinfo")
            .exists());
        assert!(!paths
            .youtube_po_provider_server_dir()
            .join(".npm_cache")
            .exists());
        shutdown_youtube_po_provider();
        if std::env::var_os("VOXVULGI_KEEP_PROVIDER_PROBE").is_none() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}
