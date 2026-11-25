//! Provider-install lineage for the YouTube download helper, kept in one JSON file beside the
//! runtime (WP-0354 R5, seam S6).
//!
//! The SQLite desktop kept this state in three tables (`provider_install_lineage`,
//! `provider_install_owner`, `provider_installed_identity`) and enforced its rules with the
//! schema-v48 triggers. The tables are gone with SQLite. The same three records now live in one
//! schema-versioned document that is rewritten atomically (temporary file, then rename), and the
//! trigger rules are the checks in `LineageDocument`:
//!
//! - a lineage starts `prepared` with a 64-hex commit nonce;
//! - the owner is a singleton and needs the exact prepared lineage and its nonce;
//! - attempt id, stage root, token digest, nonce and generation never change; the sealed
//!   directory and tree identities are set once, while `prepared`, all together;
//! - a phase moves only one legal step, only for the owner holding the lineage's nonce, and
//!   leaves `prepared` only when fully sealed;
//! - the installed identity needs the exact committed lineage and nonce;
//! - a lineage the installed identity refers to cannot be deleted.
//!
//! The file is `youtube_po_provider_install_lineage.json` in the runtime root, next to `tools`,
//! not inside the packaged trees. Nothing here opens a database. Reading never creates a file.
use super::provider_install::write_provider_install_attempt_receipt;
use super::*;

const PROVIDER_LINEAGE_SCHEMA_VERSION: u32 = 1;
const PROVIDER_LINEAGE_FILE: &str = "youtube_po_provider_install_lineage.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LineageRow {
    attempt_id: String,
    stage_root: String,
    phase: String,
    updated_at_ms: i64,
    ownership_token_digest: String,
    node_directory_identity: String,
    provider_directory_identity: String,
    node_tree_sha256: String,
    provider_tree_sha256: String,
    commit_nonce: String,
    install_generation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerRow {
    attempt_id: String,
    acquired_at_ms: i64,
    updated_at_ms: i64,
    owner_pid: u32,
    owner_process_identity: String,
    commit_nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityRow {
    lineage_attempt_id: String,
    commit_nonce: String,
    install_generation: String,
    node_directory_identity: String,
    provider_directory_identity: String,
    node_tree_sha256: String,
    provider_tree_sha256: String,
    committed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LineageDocument {
    schema_version: u32,
    lineages: Vec<LineageRow>,
    owner: Option<OwnerRow>,
    installed_identity: Option<IdentityRow>,
}

impl Default for LineageDocument {
    fn default() -> Self {
        Self { schema_version: PROVIDER_LINEAGE_SCHEMA_VERSION, lineages: Vec::new(), owner: None, installed_identity: None }
    }
}

fn refused(message: &str) -> EngineError {
    EngineError::InstallFailed(message.to_string())
}

fn is_hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `windows:<16 hex>:<32 hex>` or `unix:<digits>:<digits>`, as the v48 triggers required.
fn directory_identity_is_well_formed(value: &str) -> bool {
    if let Some(rest) = value.strip_prefix("windows:") {
        return value.len() == 57
            && rest.as_bytes().get(16) == Some(&b':')
            && rest[..16].bytes().all(|byte| byte.is_ascii_hexdigit())
            && rest[17..].bytes().all(|byte| byte.is_ascii_hexdigit());
    }
    if let Some(rest) = value.strip_prefix("unix:") {
        return rest.split_once(':').is_some_and(|(device, inode)| {
            !device.is_empty() && !inode.is_empty()
                && device.bytes().all(|byte| byte.is_ascii_digit())
                && inode.bytes().all(|byte| byte.is_ascii_digit())
        });
    }
    false
}

fn sealed_fields(row: &LineageRow) -> [&str; 4] {
    [&row.node_directory_identity, &row.provider_directory_identity, &row.node_tree_sha256, &row.provider_tree_sha256]
}

impl LineageDocument {
    fn lineage(&self, attempt_id: &str) -> Option<&LineageRow> {
        self.lineages.iter().find(|row| row.attempt_id == attempt_id)
    }

    fn identity_refers_to(&self, row: &LineageRow) -> bool {
        self.installed_identity.as_ref().is_some_and(|identity| {
            identity.lineage_attempt_id == row.attempt_id && identity.commit_nonce == row.commit_nonce
        })
    }

    /// Lineages that are not the committed lineage the installed identity refers to.
    fn unresolved_lineage_count(&self) -> usize {
        self.lineages.iter().filter(|row| !(row.phase == "committed" && self.identity_refers_to(row))).count()
    }

    /// `trg_provider_install_lineage_v48_insert_prepared`, plus the table's primary key.
    fn insert_lineage(&mut self, row: LineageRow) -> Result<()> {
        if row.phase != "prepared" || !is_hex64(&row.commit_nonce) {
            return Err(refused("provider lineage must begin prepared with a commit nonce"));
        }
        if self.lineage(&row.attempt_id).is_some() {
            return Err(refused("provider install lineage attempt already exists"));
        }
        self.lineages.push(row);
        Ok(())
    }

    /// The singleton owner and `trg_provider_install_owner_v48_requires_lineage_nonce`.
    fn insert_owner(&mut self, owner: OwnerRow) -> Result<()> {
        if self.owner.is_some() {
            return Err(refused("provider install owner already exists"));
        }
        let bound = is_hex64(&owner.commit_nonce) && self.lineage(&owner.attempt_id).is_some_and(|row| {
            row.phase == "prepared" && row.commit_nonce == owner.commit_nonce
        });
        if !bound {
            return Err(refused("provider owner requires exact prepared lineage nonce"));
        }
        self.owner = Some(owner);
        Ok(())
    }

    /// Every lineage update goes through here: immutable authority, sealed-once identities,
    /// sealed before leaving `prepared`, one legal phase step, and the owner's nonce for a step.
    fn update_lineage(&mut self, attempt_id: &str, change: impl FnOnce(&mut LineageRow)) -> Result<()> {
        let index = self.lineages.iter().position(|row| row.attempt_id == attempt_id)
            .ok_or_else(|| refused("provider install owner references a missing lineage"))?;
        let old = self.lineages[index].clone();
        let mut new = old.clone();
        change(&mut new);
        let identities_changed = sealed_fields(&new) != sealed_fields(&old);
        if new.attempt_id != old.attempt_id
            || new.stage_root != old.stage_root
            || new.ownership_token_digest != old.ownership_token_digest
            || new.commit_nonce != old.commit_nonce
            || new.install_generation != old.install_generation
            || (identities_changed && sealed_fields(&old).iter().any(|value| !value.is_empty()))
            || (identities_changed
                && (old.phase != "prepared" || sealed_fields(&new).iter().any(|value| value.is_empty())))
        {
            return Err(refused("provider lineage authority and sealed identity are immutable"));
        }
        if new.phase != old.phase {
            if old.phase == "prepared"
                && !(is_hex64(&old.install_generation)
                    && is_hex64(&old.ownership_token_digest)
                    && is_hex64(&old.node_tree_sha256)
                    && is_hex64(&old.provider_tree_sha256)
                    && directory_identity_is_well_formed(&old.node_directory_identity)
                    && directory_identity_is_well_formed(&old.provider_directory_identity))
            {
                return Err(refused("provider lineage cannot leave prepared before exact sealed authority"));
            }
            let legal = matches!(
                (old.phase.as_str(), new.phase.as_str()),
                ("prepared", "node_publish_intent")
                    | ("node_publish_intent", "node_published")
                    | ("node_published", "provider_publish_intent")
                    | ("provider_publish_intent", "provider_published")
                    | ("provider_published", "committed")
            );
            if !legal {
                return Err(refused("illegal provider lineage phase transition"));
            }
            let owned = self.owner.as_ref().is_some_and(|owner| {
                owner.attempt_id == old.attempt_id && owner.commit_nonce == old.commit_nonce
            });
            if !owned {
                return Err(refused("provider lineage transition requires exact owner nonce"));
            }
        }
        self.lineages[index] = new;
        Ok(())
    }

    /// `trg_provider_installed_identity_v48_requires_lineage_insert` and `_update`.
    fn set_installed_identity(&mut self, identity: IdentityRow) -> Result<()> {
        let well_formed = is_hex64(&identity.commit_nonce)
            && is_hex64(&identity.install_generation)
            && is_hex64(&identity.node_tree_sha256)
            && is_hex64(&identity.provider_tree_sha256)
            && directory_identity_is_well_formed(&identity.node_directory_identity)
            && directory_identity_is_well_formed(&identity.provider_directory_identity)
            && !identity.lineage_attempt_id.is_empty();
        let committed = self.lineages.iter().any(|row| {
            row.attempt_id == identity.lineage_attempt_id
                && row.phase == "committed"
                && row.commit_nonce == identity.commit_nonce
                && row.install_generation == identity.install_generation
                && row.node_directory_identity == identity.node_directory_identity
                && row.provider_directory_identity == identity.provider_directory_identity
                && row.node_tree_sha256 == identity.node_tree_sha256
                && row.provider_tree_sha256 == identity.provider_tree_sha256
        });
        if !well_formed || !committed {
            return Err(refused("provider installed identity requires exact committed lineage nonce"));
        }
        self.installed_identity = Some(identity);
        Ok(())
    }

    /// `trg_provider_install_lineage_v48_preserve_installed_reference`; the owner of a deleted
    /// lineage goes with it, as the owner table's foreign key cascaded. Returns rows deleted.
    fn delete_lineages(&mut self, matches: impl Fn(&LineageRow) -> bool) -> Result<usize> {
        if self.lineages.iter().any(|row| matches(row) && self.identity_refers_to(row)) {
            return Err(refused("provider installed lineage cannot be deleted while referenced"));
        }
        let before = self.lineages.len();
        self.lineages.retain(|row| !matches(row));
        if self.owner.as_ref().is_some_and(|owner| self.lineage(&owner.attempt_id).is_none()) {
            self.owner = None;
        }
        Ok(before - self.lineages.len())
    }

    /// Committed lineages of earlier installs that the installed identity no longer refers to.
    fn delete_superseded_committed_lineages(&mut self, keep_attempt_id: &str) -> Result<()> {
        let referenced = self.installed_identity.clone();
        self.delete_lineages(|row| {
            row.phase == "committed"
                && row.attempt_id != keep_attempt_id
                && !referenced.as_ref().is_some_and(|identity| {
                    identity.lineage_attempt_id == row.attempt_id && identity.commit_nonce == row.commit_nonce
                })
        }).map(|_| ())
    }
}

pub(super) fn provider_install_lineage_path(paths: &AppPaths) -> PathBuf {
    paths.runtime_generation_root().join(PROVIDER_LINEAGE_FILE)
}

fn lineage_file_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The stored document, or an empty one when no install has ever been recorded here.
fn read_document(paths: &AppPaths) -> Result<LineageDocument> {
    let path = provider_install_lineage_path(paths);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(LineageDocument::default()),
        Err(error) => return Err(error.into()),
    };
    let document: LineageDocument = serde_json::from_slice(&bytes).map_err(|error| {
        EngineError::InstallFailed(format!(
            "provider install lineage file is not valid ({}): {error}; explicit recovery is required",
            path.display()
        ))
    })?;
    if document.schema_version != PROVIDER_LINEAGE_SCHEMA_VERSION {
        return Err(EngineError::InstallFailed(format!(
            "provider install lineage file has unsupported schema {} ({})",
            document.schema_version,
            path.display()
        )));
    }
    Ok(document)
}

/// One atomic change: every check runs against a copy, and the file is replaced (temporary file,
/// then rename) only when the whole change was accepted and altered something.
fn transact<T>(paths: &AppPaths, change: impl FnOnce(&mut LineageDocument) -> Result<T>) -> Result<T> {
    let _guard = lineage_file_lock();
    let before = read_document(paths)?;
    let mut after = before.clone();
    let value = change(&mut after)?;
    if after != before {
        let path = provider_install_lineage_path(paths);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::persistence::atomic_write_text(&path, &format!("{}\n", serde_json::to_string_pretty(&after)?))?;
    }
    Ok(value)
}

fn read<T>(paths: &AppPaths, view: impl FnOnce(&LineageDocument) -> Result<T>) -> Result<T> {
    let _guard = lineage_file_lock();
    view(&read_document(paths)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProviderIdentityCommitOutcome {
    pub(super) committed: bool,
    pub(super) receipt_written: bool,
}

pub(super) fn provider_phase_transition_allowed(before: Option<&str>, after: &str) -> bool {
    matches!(
        (before, after),
        (None, "prepared")
            | (Some("prepared"), "prepared" | "node_publish_intent")
            | (Some("node_publish_intent"), "node_publish_intent" | "node_published")
            | (Some("node_published"), "node_published" | "provider_publish_intent")
            | (Some("provider_publish_intent"), "provider_publish_intent" | "provider_published")
            | (Some("provider_published"), "provider_published" | "committed")
            | (Some("committed"), "committed")
    )
}

fn identity_row(identity: &ProviderInstalledIdentity) -> IdentityRow {
    IdentityRow {
        lineage_attempt_id: identity.lineage_attempt_id.clone(),
        commit_nonce: identity.commit_nonce.clone(),
        install_generation: identity.install_generation.clone(),
        node_directory_identity: identity.node_directory_identity.clone(),
        provider_directory_identity: identity.provider_directory_identity.clone(),
        node_tree_sha256: identity.node_tree_sha256.clone(),
        provider_tree_sha256: identity.provider_tree_sha256.clone(),
        committed_at_ms: now_ms(),
    }
}

pub(super) fn require_exact_committed_provider_identity_lineage(
    paths: &AppPaths,
    identity: &ProviderInstalledIdentity,
) -> Result<()> {
    if identity.lineage_attempt_id.is_empty() || identity.commit_nonce.is_empty() {
        return Err(refused("provider installed identity is not bound to v48 committed lineage"));
    }
    let bound = read(paths, |document| {
        Ok(document.lineages.iter().filter(|row| {
            row.attempt_id == identity.lineage_attempt_id
                && row.commit_nonce == identity.commit_nonce
                && row.phase == "committed"
                && row.install_generation == identity.install_generation
                && row.node_directory_identity == identity.node_directory_identity
                && row.provider_directory_identity == identity.provider_directory_identity
                && row.node_tree_sha256 == identity.node_tree_sha256
                && row.provider_tree_sha256 == identity.provider_tree_sha256
        }).count())
    })?;
    if bound != 1 {
        return Err(refused("provider installed identity has no exact committed v48 lineage"));
    }
    Ok(())
}

pub(super) fn commit_adopted_provider_identity(
    paths: &AppPaths,
    verified: ProviderInstalledIdentity,
) -> Result<()> {
    if let Some(existing) = load_provider_installed_identity(paths)? {
        let legacy_unbound = existing.lineage_attempt_id.is_empty() && existing.commit_nonce.is_empty();
        let same_bytes = existing.install_generation == verified.install_generation
            && existing.node_tree_sha256.eq_ignore_ascii_case(&verified.node_tree_sha256)
            && existing.provider_tree_sha256.eq_ignore_ascii_case(&verified.provider_tree_sha256);
        let same_directories = existing.node_directory_identity == verified.node_directory_identity
            && existing.provider_directory_identity == verified.provider_directory_identity;
        if !legacy_unbound {
            if same_bytes && same_directories {
                return Ok(());
            }
            require_exact_committed_provider_identity_lineage(paths, &existing)?;
            if !same_bytes {
                return Err(refused("provider installed identity conflicts with the authenticated destination bytes"));
            }
            // A managed-runtime update or reinstall publishes the same executable-pinned bytes
            // into a new immutable generation, so its directory object identities legitimately
            // change. The caller has already authenticated both complete trees against the
            // executable pins. Commit a fresh lineage for those exact bytes; never carry the old
            // directory identities across generations.
        }
        if legacy_unbound && !(same_bytes && same_directories) {
            return Err(refused("legacy provider identity does not match the executable-pinned destination bytes"));
        }
    }

    let attempt_id = uuid::Uuid::new_v4().to_string();
    let commit_nonce = random_provider_authority_nonce();
    let ownership_token_digest = provider_ownership_token_digest(&format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    ));
    let stage_root = paths.tools_dir().join(format!("youtube_po_provider_stage_{attempt_id}"));
    let current_pid = std::process::id();
    let current_process_identity = provider_process_identity(current_pid)
        .ok_or_else(|| refused("could not establish offline provider adoption process identity"))?;
    transact(paths, |document| {
        if document.owner.is_some() || document.unresolved_lineage_count() != 0 {
            return Err(refused("offline provider adoption refused active or unresolved install lineage"));
        }
        let timestamp = now_ms();
        document.insert_lineage(LineageRow {
            attempt_id: attempt_id.clone(),
            stage_root: stage_root.to_string_lossy().to_string(),
            phase: "prepared".to_string(),
            updated_at_ms: timestamp,
            ownership_token_digest: ownership_token_digest.clone(),
            node_directory_identity: String::new(),
            provider_directory_identity: String::new(),
            node_tree_sha256: String::new(),
            provider_tree_sha256: String::new(),
            commit_nonce: commit_nonce.clone(),
            install_generation: verified.install_generation.clone(),
        })?;
        document.insert_owner(OwnerRow {
            attempt_id: attempt_id.clone(),
            acquired_at_ms: timestamp,
            updated_at_ms: timestamp,
            owner_pid: current_pid,
            owner_process_identity: current_process_identity.clone(),
            commit_nonce: commit_nonce.clone(),
        })?;
        document.update_lineage(&attempt_id, |row| {
            row.node_directory_identity = verified.node_directory_identity.clone();
            row.provider_directory_identity = verified.provider_directory_identity.clone();
            row.node_tree_sha256 = verified.node_tree_sha256.clone();
            row.provider_tree_sha256 = verified.provider_tree_sha256.clone();
        })?;
        for after in ["node_publish_intent", "node_published", "provider_publish_intent", "provider_published", "committed"] {
            document.update_lineage(&attempt_id, |row| {
                row.phase = after.to_string();
                row.updated_at_ms = now_ms();
            }).map_err(|error| EngineError::InstallFailed(format!(
                "offline provider adoption lost its legal lineage transition: {error}"
            )))?;
        }
        document.set_installed_identity(identity_row(&ProviderInstalledIdentity {
            lineage_attempt_id: attempt_id.clone(),
            commit_nonce: commit_nonce.clone(),
            ..verified.clone()
        }))?;
        document.owner = None;
        document.delete_superseded_committed_lineages(&attempt_id)
    })?;
    // WP-0321 S3: a commit here means the provider was freshly installed, reinstalled, or
    // repaired; the previous receipt no longer describes trustworthy on-disk bytes.
    delete_provider_tree_identity_receipt(&paths.youtube_po_provider_server_dir());
    Ok(())
}

pub(super) fn claim_provider_install_owner(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    ownership_token_digest: &str,
    commit_nonce: &str,
) -> Result<()> {
    if commit_nonce.len() < 32 {
        return Err(refused("provider install commit nonce is invalid"));
    }
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    let current_pid = std::process::id();
    let current_process_identity = provider_process_identity(current_pid)
        .ok_or_else(|| refused("could not establish the provider install owner process identity"))?;
    transact(paths, |document| {
        if let Some(owner) = document.owner.clone() {
            if owner.attempt_id != attempt_id {
                return Err(EngineError::InstallFailed(format!(
                    "provider install is already owned by active attempt {}; explicit recovery is required",
                    owner.attempt_id
                )));
            }
            if owner.owner_pid != current_pid || owner.owner_process_identity != current_process_identity {
                return Err(refused("provider install owner process identity does not match this process"));
            }
            let reclaimable = document.lineage(attempt_id).is_some_and(|row| {
                Path::new(&row.stage_root) == stage_root
                    && row.phase == "prepared"
                    && row.ownership_token_digest == ownership_token_digest
                    && owner.commit_nonce == commit_nonce
            });
            if !reclaimable {
                return Err(refused("provider install owner cannot be re-claimed after publication began"));
            }
            if let Some(owner) = document.owner.as_mut() {
                owner.updated_at_ms = now_ms();
            }
            return Ok(());
        }
        if document.unresolved_lineage_count() != 0 {
            return Err(refused("unowned provider install lineage requires explicit recovery"));
        }
        let timestamp = now_ms();
        document.insert_lineage(LineageRow {
            attempt_id: attempt_id.to_string(),
            stage_root: stage_root.to_string_lossy().to_string(),
            phase: "prepared".to_string(),
            updated_at_ms: timestamp,
            ownership_token_digest: ownership_token_digest.to_string(),
            node_directory_identity: String::new(),
            provider_directory_identity: String::new(),
            node_tree_sha256: String::new(),
            provider_tree_sha256: String::new(),
            commit_nonce: commit_nonce.to_string(),
            install_generation: provider_install_generation(),
        })?;
        document.insert_owner(OwnerRow {
            attempt_id: attempt_id.to_string(),
            acquired_at_ms: timestamp,
            updated_at_ms: timestamp,
            owner_pid: current_pid,
            owner_process_identity: current_process_identity.clone(),
            commit_nonce: commit_nonce.to_string(),
        })
    })?;
    let _ = write_provider_install_attempt_receipt(paths, attempt_id, &stage_root, "prepared");
    Ok(())
}

pub(super) fn persist_provider_install_lineage(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    phase: &str,
) -> Result<()> {
    if !PROVIDER_INSTALL_PHASES.contains(&phase) {
        return Err(refused("provider install lineage has an invalid phase"));
    }
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    transact(paths, |document| {
        let owner = document.owner.clone()
            .ok_or_else(|| refused("provider install lineage has no authoritative owner"))?;
        if owner.attempt_id != attempt_id {
            return Err(refused("provider install lineage update was rejected for a non-owner attempt"));
        }
        let Some(existing) = document.lineage(attempt_id).cloned() else {
            return Err(refused(if provider_phase_transition_allowed(None, phase) {
                "provider install owner references a missing lineage"
            } else {
                "provider install lineage must begin in prepared phase"
            }));
        };
        if Path::new(&existing.stage_root) != stage_root
            || !provider_phase_transition_allowed(Some(&existing.phase), phase)
            || existing.commit_nonce != owner.commit_nonce
        {
            return Err(refused("provider install lineage phase/root transition was rejected"));
        }
        if phase != "prepared"
            && (existing.install_generation.is_empty()
                || existing.ownership_token_digest.is_empty()
                || sealed_fields(&existing).iter().any(|value| value.is_empty()))
        {
            return Err(refused(
                "provider publication requires generation, sealed token, directory, and complete-tree identities",
            ));
        }
        document.update_lineage(attempt_id, |row| {
            row.phase = phase.to_string();
            row.updated_at_ms = now_ms();
        })
    })?;
    let _ = write_provider_install_attempt_receipt(paths, attempt_id, &stage_root, phase);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn seal_provider_install_lineage(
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
    let sealed = transact(paths, |document| {
        let sealable = document.lineage(attempt_id).is_some_and(|row| {
            Path::new(&row.stage_root) == stage_root
                && row.phase == "prepared"
                && document.owner.as_ref().is_some_and(|owner| {
                    owner.attempt_id == attempt_id && owner.commit_nonce == row.commit_nonce
                })
        });
        if !sealable {
            return Ok(false);
        }
        document.update_lineage(attempt_id, |row| {
            row.ownership_token_digest = ownership_token_digest.to_string();
            row.node_directory_identity = node_directory_identity.to_string();
            row.provider_directory_identity = provider_directory_identity.to_string();
            row.node_tree_sha256 = node_tree_sha256.to_string();
            row.provider_tree_sha256 = provider_tree_sha256.to_string();
            row.updated_at_ms = now_ms();
        })?;
        Ok(true)
    });
    match sealed {
        Ok(true) => Ok(()),
        Ok(false) => Err(refused("provider install lineage could not be sealed before publication")),
        Err(error) => Err(EngineError::InstallFailed(format!(
            "provider install lineage could not be sealed before publication: {error}"
        ))),
    }
}

pub(super) fn commit_provider_installed_identity(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
) -> Result<ProviderIdentityCommitOutcome> {
    commit_provider_installed_identity_with_receipt(paths, attempt_id, stage_root, |paths, attempt, root| {
        write_provider_install_attempt_receipt(paths, attempt, root, "committed")
    })
}

pub(super) fn commit_provider_installed_identity_with_receipt<W>(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    write_receipt: W,
) -> Result<ProviderIdentityCommitOutcome>
where
    W: FnOnce(&AppPaths, &str, &Path) -> Result<()>,
{
    let stage_root = validated_provider_stage_root(paths, attempt_id, stage_root)?;
    transact(paths, |document| {
        let published = document.lineage(attempt_id).filter(|row| {
            Path::new(&row.stage_root) == stage_root
                && row.phase == "provider_published"
                && document.owner.as_ref().is_some_and(|owner| owner.attempt_id == attempt_id)
        }).cloned().ok_or_else(|| refused("provider installed identity commit lost its publication lineage"))?;
        document.update_lineage(attempt_id, |row| {
            row.phase = "committed".to_string();
            row.updated_at_ms = now_ms();
        })?;
        document.set_installed_identity(IdentityRow {
            lineage_attempt_id: attempt_id.to_string(),
            commit_nonce: published.commit_nonce.clone(),
            install_generation: provider_install_generation(),
            node_directory_identity: published.node_directory_identity.clone(),
            provider_directory_identity: published.provider_directory_identity.clone(),
            node_tree_sha256: published.node_tree_sha256.clone(),
            provider_tree_sha256: published.provider_tree_sha256.clone(),
            committed_at_ms: now_ms(),
        })?;
        document.delete_superseded_committed_lineages(attempt_id)
    })?;
    let receipt_written = write_receipt(paths, attempt_id, &stage_root).is_ok();
    Ok(ProviderIdentityCommitOutcome { committed: true, receipt_written })
}

pub(super) fn load_provider_installed_identity(paths: &AppPaths) -> Result<Option<ProviderInstalledIdentity>> {
    read(paths, |document| {
        Ok(document.installed_identity.as_ref().map(|identity| ProviderInstalledIdentity {
            lineage_attempt_id: identity.lineage_attempt_id.clone(),
            commit_nonce: identity.commit_nonce.clone(),
            install_generation: identity.install_generation.clone(),
            node_directory_identity: identity.node_directory_identity.clone(),
            provider_directory_identity: identity.provider_directory_identity.clone(),
            node_tree_sha256: identity.node_tree_sha256.clone(),
            provider_tree_sha256: identity.provider_tree_sha256.clone(),
        }))
    })
}

pub(super) fn load_provider_install_lineage(paths: &AppPaths) -> Result<Option<ProviderInstallLineage>> {
    read(paths, |document| {
        let unresolved = document.unresolved_lineage_count();
        let owned = document.owner.as_ref().and_then(|owner| {
            document.lineage(&owner.attempt_id).map(|row| ProviderInstallLineage {
                attempt_id: row.attempt_id.clone(),
                stage_root: PathBuf::from(&row.stage_root),
                phase: row.phase.clone(),
                install_generation: row.install_generation.clone(),
                ownership_token_digest: row.ownership_token_digest.clone(),
                node_directory_identity: row.node_directory_identity.clone(),
                provider_directory_identity: row.provider_directory_identity.clone(),
                node_tree_sha256: row.node_tree_sha256.clone(),
                provider_tree_sha256: row.provider_tree_sha256.clone(),
                commit_nonce: row.commit_nonce.clone(),
                owner_pid: owner.owner_pid,
                owner_process_identity: owner.owner_process_identity.clone(),
            })
        });
        let settled_committed_owner =
            owned.as_ref().is_some_and(|row| unresolved == 0 && row.phase == "committed");
        if (owned.is_none() && unresolved != 0)
            || (owned.is_some() && unresolved != 1 && !settled_committed_owner)
        {
            return Err(refused(
                "provider install lineage has no unambiguous authoritative owner; explicit recovery is required",
            ));
        }
        Ok(owned)
    })
}

pub(super) fn delete_provider_install_lineage(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    transact(paths, |document| document.delete_lineages(|row| row.attempt_id == attempt_id).map(|_| ()))
}

pub(super) fn release_provider_install_owner(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    transact(paths, |document| {
        let releasable = document.owner.as_ref().is_some_and(|owner| {
            owner.attempt_id == attempt_id && document.lineage(attempt_id).is_some_and(|row| {
                row.phase == "committed" && row.commit_nonce == owner.commit_nonce
            })
        });
        if !releasable {
            return Err(refused("provider committed owner release lost its exact lineage"));
        }
        document.owner = None;
        Ok(())
    })
}

pub(super) fn abort_prepublication_provider_install(paths: &AppPaths, attempt_id: &str) -> Result<()> {
    let stage_root = transact(paths, |document| {
        let state = document.owner.as_ref().filter(|owner| owner.attempt_id == attempt_id).and_then(|owner| {
            document.lineage(attempt_id).filter(|row| row.commit_nonce == owner.commit_nonce)
                .map(|row| (row.stage_root.clone(), row.phase.clone(), owner.owner_pid, owner.owner_process_identity.clone()))
        });
        let Some((stage_root, phase, owner_pid, owner_process_identity)) = state else {
            return Ok(None);
        };
        if phase != "prepared"
            || owner_pid != std::process::id()
            || provider_process_identity(owner_pid).as_deref() != Some(owner_process_identity.as_str())
        {
            return Err(refused("provider prepublication cleanup refused non-prepared or foreign owner"));
        }
        document.owner = None;
        document.delete_lineages(|row| row.attempt_id == attempt_id && row.phase == "prepared")?;
        Ok(Some(stage_root))
    })?;
    let Some(stage_root) = stage_root else {
        return Ok(());
    };
    let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
    let stage_root = PathBuf::from(stage_root);
    if stage_root.exists() {
        let _ = std::fs::remove_dir_all(stage_root);
    }
    Ok(())
}

pub(super) fn abort_owned_provider_install_after_complete_rollback(
    paths: &AppPaths,
    attempt_id: &str,
) -> Result<()> {
    let lineage = load_provider_install_lineage(paths)?
        .ok_or_else(|| refused("provider rollback cleanup could not find its durable lineage"))?;
    if lineage.attempt_id != attempt_id
        || lineage.phase == "committed"
        || lineage.owner_pid != std::process::id()
        || provider_process_identity(lineage.owner_pid).as_deref() != Some(lineage.owner_process_identity.as_str())
    {
        return Err(refused("provider rollback cleanup refused committed or foreign ownership"));
    }
    if paths.node_runtime_dir().exists() || paths.youtube_po_provider_dir().exists() {
        return Err(refused("provider rollback cleanup refused while a published destination remains"));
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
    transact(paths, |document| {
        let owned = document.owner.as_ref().is_some_and(|owner| {
            owner.attempt_id == attempt_id && owner.commit_nonce == lineage.commit_nonce
        });
        document.owner = if owned { None } else { document.owner.clone() };
        let deleted = document.delete_lineages(|row| {
            row.attempt_id == attempt_id && row.commit_nonce == lineage.commit_nonce && row.phase != "committed"
        })?;
        if !owned || deleted != 1 {
            return Err(refused("provider rollback cleanup lost its exact owner or lineage"));
        }
        Ok(())
    })?;
    let _ = std::fs::remove_file(provider_install_attempt_receipt_path(paths));
    std::fs::remove_dir_all(stage_root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHASES: [&str; 6] = [
        "prepared", "node_publish_intent", "node_published", "provider_publish_intent", "provider_published", "committed",
    ];

    fn hex(byte: char) -> String {
        byte.to_string().repeat(64)
    }

    fn directory(byte: char) -> String {
        format!("windows:{}:{}", byte.to_string().repeat(16), byte.to_string().repeat(32))
    }

    fn prepared(attempt: &str, nonce: &str) -> LineageRow {
        LineageRow {
            attempt_id: attempt.into(), stage_root: format!("stage-{attempt}"), phase: "prepared".into(),
            updated_at_ms: 1, ownership_token_digest: hex('D'), node_directory_identity: String::new(),
            provider_directory_identity: String::new(), node_tree_sha256: String::new(),
            provider_tree_sha256: String::new(), commit_nonce: nonce.into(), install_generation: hex('9'),
        }
    }

    fn owner(attempt: &str, nonce: &str) -> OwnerRow {
        OwnerRow {
            attempt_id: attempt.into(), acquired_at_ms: 1, updated_at_ms: 1, owner_pid: 1,
            owner_process_identity: "process".into(), commit_nonce: nonce.into(),
        }
    }

    fn seal(document: &mut LineageDocument, attempt: &str) -> Result<()> {
        document.update_lineage(attempt, |row| {
            row.node_directory_identity = directory('a');
            row.provider_directory_identity = directory('b');
            row.node_tree_sha256 = hex('1');
            row.provider_tree_sha256 = hex('2');
        })
    }

    fn owned_sealed(attempt: &str, nonce: &str) -> LineageDocument {
        let mut document = LineageDocument::default();
        document.insert_lineage(prepared(attempt, nonce)).unwrap();
        document.insert_owner(owner(attempt, nonce)).unwrap();
        seal(&mut document, attempt).unwrap();
        document
    }

    fn advance(document: &mut LineageDocument, attempt: &str, to: &str) -> Result<()> {
        document.update_lineage(attempt, |row| row.phase = to.into())
    }

    fn committed_identity(document: &LineageDocument, attempt: &str) -> IdentityRow {
        let row = document.lineage(attempt).unwrap();
        IdentityRow {
            lineage_attempt_id: attempt.into(), commit_nonce: row.commit_nonce.clone(),
            install_generation: row.install_generation.clone(),
            node_directory_identity: row.node_directory_identity.clone(),
            provider_directory_identity: row.provider_directory_identity.clone(),
            node_tree_sha256: row.node_tree_sha256.clone(), provider_tree_sha256: row.provider_tree_sha256.clone(),
            committed_at_ms: 5,
        }
    }

    fn message<T: std::fmt::Debug>(result: Result<T>) -> String {
        result.expect_err("the rule must refuse this change").to_string()
    }

    #[test]
    fn wp0354_lineage_starts_prepared_with_a_64_hex_nonce_and_a_unique_attempt() {
        let mut document = LineageDocument::default();
        let mut started_late = prepared("a", &hex('c'));
        started_late.phase = "node_published".into();
        assert!(message(document.insert_lineage(started_late)).contains("must begin prepared"));
        for nonce in ["", "abc", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
            assert!(message(document.insert_lineage(prepared("a", nonce))).contains("commit nonce"), "{nonce}");
        }
        document.insert_lineage(prepared("a", &hex('c'))).unwrap();
        assert!(message(document.insert_lineage(prepared("a", &hex('d')))).contains("already exists"));
    }

    #[test]
    fn wp0354_owner_is_a_singleton_bound_to_the_exact_prepared_lineage_nonce() {
        let mut document = LineageDocument::default();
        assert!(message(document.insert_owner(owner("a", &hex('c')))).contains("exact prepared lineage nonce"));
        document.insert_lineage(prepared("a", &hex('c'))).unwrap();
        assert!(message(document.insert_owner(owner("a", &hex('d')))).contains("exact prepared lineage nonce"));
        assert!(message(document.insert_owner(owner("b", &hex('c')))).contains("exact prepared lineage nonce"));
        document.insert_owner(owner("a", &hex('c'))).unwrap();
        document.insert_lineage(prepared("b", &hex('e'))).unwrap();
        assert!(message(document.insert_owner(owner("b", &hex('e')))).contains("already exists"));
        // An owner cannot be created for a lineage that already left prepared.
        let mut published = owned_sealed("a", &hex('c'));
        advance(&mut published, "a", "node_publish_intent").unwrap();
        published.owner = None;
        assert!(message(published.insert_owner(owner("a", &hex('c')))).contains("exact prepared lineage nonce"));
    }

    #[test]
    fn wp0354_phase_matrix_allows_only_the_next_step_for_the_owner_nonce() {
        for (from_index, from) in PHASES.iter().enumerate() {
            for (to_index, to) in PHASES.iter().enumerate() {
                let mut document = owned_sealed("a", &hex('c'));
                for step in &PHASES[1..=from_index] {
                    advance(&mut document, "a", step).unwrap();
                }
                assert_eq!(document.lineage("a").unwrap().phase, *from);
                let outcome = advance(&mut document, "a", to);
                let legal = to_index == from_index || to_index == from_index + 1;
                assert_eq!(outcome.is_ok(), legal, "{from} -> {to}");
                if !legal {
                    assert!(message(outcome).contains("illegal provider lineage phase transition"), "{from} -> {to}");
                    assert_eq!(document.lineage("a").unwrap().phase, *from, "a refused step changes nothing");
                }
                assert_eq!(provider_phase_transition_allowed(Some(from), to), legal, "{from} -> {to}");
            }
        }
        assert!(provider_phase_transition_allowed(None, "prepared"));
        assert!(!provider_phase_transition_allowed(None, "committed"));
        assert!(message(advance(&mut owned_sealed("a", &hex('c')), "a", "unknown")).contains("illegal"));

        // No owner, another attempt's owner, or an owner with another nonce: no step.
        for other in [None, Some(owner("b", &hex('c'))), Some(owner("a", &hex('d')))] {
            let mut document = owned_sealed("a", &hex('c'));
            document.owner = other;
            assert!(message(advance(&mut document, "a", "node_publish_intent")).contains("exact owner nonce"));
        }
    }

    #[test]
    fn wp0354_lineage_cannot_leave_prepared_before_it_is_fully_sealed() {
        let mut document = LineageDocument::default();
        document.insert_lineage(prepared("a", &hex('c'))).unwrap();
        document.insert_owner(owner("a", &hex('c'))).unwrap();
        assert!(message(advance(&mut document, "a", "node_publish_intent")).contains("before exact sealed authority"));
        for spoil in [
            (|row: &mut LineageRow| row.install_generation = "short".into()) as fn(&mut LineageRow),
            |row| row.ownership_token_digest = "nothex".into(),
            |row| row.node_tree_sha256 = "x".repeat(64),
            |row| row.provider_directory_identity = "windows:zz".into(),
            |row| row.node_directory_identity = "unix::7".into(),
        ] {
            let mut document = owned_sealed("a", &hex('c'));
            spoil(&mut document.lineages[0]);
            assert!(message(advance(&mut document, "a", "node_publish_intent")).contains("before exact sealed authority"));
        }
        for accepted in ["unix:12:345", directory('f').as_str()] {
            assert!(directory_identity_is_well_formed(accepted), "{accepted}");
        }
        for rejected in ["", "windows:1:2", "unix:12", "unix:a:1", "unix:1:", "other:1:2"] {
            assert!(!directory_identity_is_well_formed(rejected), "{rejected}");
        }
    }

    #[test]
    fn wp0354_authority_fields_are_immutable_and_identities_are_sealed_once_while_prepared() {
        for change in [
            (|row: &mut LineageRow| row.attempt_id = "other".into()) as fn(&mut LineageRow),
            |row| row.stage_root = "elsewhere".into(),
            |row| row.ownership_token_digest = "E".repeat(64),
            |row| row.commit_nonce = "e".repeat(64),
            |row| row.install_generation = "8".repeat(64),
            |row| row.node_tree_sha256 = "7".repeat(64),
            |row| row.provider_directory_identity = format!("windows:{}:{}", "c".repeat(16), "c".repeat(32)),
        ] {
            let mut document = owned_sealed("a", &hex('c'));
            let before = document.clone();
            assert!(message(document.update_lineage("a", change)).contains("authority and sealed identity are immutable"));
            assert_eq!(document, before);
        }
        // Sealing must set all four identities at once, and only while prepared.
        let mut document = LineageDocument::default();
        document.insert_lineage(prepared("a", &hex('c'))).unwrap();
        assert!(message(document.update_lineage("a", |row| row.node_tree_sha256 = hex('1'))).contains("immutable"));
        seal(&mut document, "a").unwrap();
        assert!(message(seal(&mut document, "a").and_then(|_| document.update_lineage("a", |row| row.node_tree_sha256 = hex('3'))))
            .contains("immutable"));
        // Other bookkeeping may change freely.
        document.update_lineage("a", |row| row.updated_at_ms = 99).unwrap();
        assert!(message(document.update_lineage("missing", |row| row.updated_at_ms = 1)).contains("missing lineage"));
    }

    #[test]
    fn wp0354_installed_identity_needs_the_exact_committed_lineage_and_keeps_it_from_deletion() {
        let mut document = owned_sealed("a", &hex('c'));
        for step in &PHASES[1..5] {
            advance(&mut document, "a", step).unwrap();
        }
        let identity = committed_identity(&document, "a");
        assert!(message(document.set_installed_identity(identity.clone())).contains("exact committed lineage nonce"));
        advance(&mut document, "a", "committed").unwrap();
        for spoil in [
            (|identity: &mut IdentityRow| identity.commit_nonce = "e".repeat(64)) as fn(&mut IdentityRow),
            |identity| identity.lineage_attempt_id = String::new(),
            |identity| identity.lineage_attempt_id = "b".into(),
            |identity| identity.install_generation = "8".repeat(64),
            |identity| identity.node_tree_sha256 = "7".repeat(64),
            |identity| identity.provider_directory_identity = "unix:1:2".into(),
            |identity| identity.node_directory_identity = "broken".into(),
        ] {
            let mut wrong = identity.clone();
            spoil(&mut wrong);
            assert!(message(document.set_installed_identity(wrong)).contains("exact committed lineage nonce"));
            assert_eq!(document.installed_identity, None);
        }
        document.set_installed_identity(identity).unwrap();
        assert_eq!(document.unresolved_lineage_count(), 0);
        assert!(message(document.delete_lineages(|row| row.attempt_id == "a")).contains("cannot be deleted while referenced"));
        assert_eq!(document.lineages.len(), 1);

        // A later committed install supersedes it; only then may the old lineage go.
        document.owner = None;
        document.insert_lineage(prepared("b", &hex('e'))).unwrap();
        document.insert_owner(owner("b", &hex('e'))).unwrap();
        assert_eq!(document.unresolved_lineage_count(), 1);
        seal(&mut document, "b").unwrap();
        for step in &PHASES[1..] {
            advance(&mut document, "b", step).unwrap();
        }
        document.delete_superseded_committed_lineages("b").unwrap();
        assert_eq!(document.lineages.len(), 2, "the referenced lineage stays until the identity moves");
        let next = committed_identity(&document, "b");
        document.set_installed_identity(next).unwrap();
        document.delete_superseded_committed_lineages("b").unwrap();
        assert_eq!(document.lineages.iter().map(|row| row.attempt_id.as_str()).collect::<Vec<_>>(), ["b"]);
        // Deleting an owned lineage removes its owner with it.
        let mut owned = owned_sealed("x", &hex('c'));
        assert_eq!(owned.delete_lineages(|row| row.attempt_id == "x").unwrap(), 1);
        assert_eq!(owned.owner, None);
    }

    fn real_directory_identity(path: &Path) -> String {
        std::fs::create_dir_all(path).unwrap();
        provider_directory_identity(path).unwrap()
    }

    fn verified(paths: &AppPaths, generation: char) -> ProviderInstalledIdentity {
        ProviderInstalledIdentity {
            lineage_attempt_id: String::new(), commit_nonce: String::new(), install_generation: hex(generation),
            node_directory_identity: real_directory_identity(&paths.node_runtime_dir()),
            provider_directory_identity: real_directory_identity(&paths.youtube_po_provider_dir()),
            node_tree_sha256: hex('1'), provider_tree_sha256: hex('2'),
        }
    }

    #[test]
    fn wp0354_reading_creates_nothing_and_a_change_is_one_atomic_schema_versioned_file() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("runtime"));
        let file = provider_install_lineage_path(&paths);
        assert_eq!(file, paths.runtime_generation_root().join("youtube_po_provider_install_lineage.json"));
        assert!(!file.starts_with(paths.tools_dir()), "the file is beside the packaged trees, not inside them");
        assert_eq!(load_provider_installed_identity(&paths).unwrap(), None);
        assert!(load_provider_install_lineage(&paths).unwrap().is_none());
        assert!(!file.exists() && !directory.path().join("runtime").exists(), "a read must not create anything");

        // A refused change writes nothing at all.
        assert!(transact(&paths, |document| {
            document.insert_lineage(prepared("a", &hex('c')))?;
            document.insert_owner(owner("a", &hex('d')))
        }).is_err());
        assert!(!file.exists());

        commit_adopted_provider_identity(&paths, verified(&paths, '9')).unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(stored["schema_version"], 1);
        assert_eq!(stored["owner"], serde_json::Value::Null);
        assert_eq!(stored["lineages"].as_array().unwrap().len(), 1);
        assert_eq!(stored["lineages"][0]["phase"], "committed");
        assert_eq!(stored["installed_identity"]["lineage_attempt_id"], stored["lineages"][0]["attempt_id"]);
        let leftovers: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("lineage") && name != "youtube_po_provider_install_lineage.json").collect();
        assert!(leftovers.is_empty(), "no temporary file may remain: {leftovers:?}");

        // Another schema or a damaged file is refused, never overwritten.
        let original = std::fs::read(&file).unwrap();
        let mut newer = stored.clone();
        newer["schema_version"] = serde_json::json!(2);
        std::fs::write(&file, serde_json::to_vec(&newer).unwrap()).unwrap();
        assert!(message(load_provider_installed_identity(&paths)).contains("unsupported schema"));
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(message(load_provider_install_lineage(&paths)).contains("not valid"));
        assert!(commit_adopted_provider_identity(&paths, verified(&paths, '9')).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ not json");
        std::fs::write(&file, original).unwrap();
    }

    #[test]
    fn wp0354_adoption_is_idempotent_rebinds_same_bytes_and_refuses_changed_bytes_or_a_live_owner() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("runtime"));
        let first = verified(&paths, '9');
        commit_adopted_provider_identity(&paths, first.clone()).unwrap();
        let committed = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert!(is_hex64(&committed.commit_nonce) && !committed.lineage_attempt_id.is_empty());
        require_exact_committed_provider_identity_lineage(&paths, &committed).unwrap();
        assert!(message(require_exact_committed_provider_identity_lineage(&paths, &first)).contains("not bound"));
        let mut forged = committed.clone();
        forged.commit_nonce = hex('e');
        assert!(message(require_exact_committed_provider_identity_lineage(&paths, &forged)).contains("no exact committed"));

        // The same bytes in the same directories: nothing changes.
        let before = std::fs::read(provider_install_lineage_path(&paths)).unwrap();
        commit_adopted_provider_identity(&paths, first.clone()).unwrap();
        assert_eq!(std::fs::read(provider_install_lineage_path(&paths)).unwrap(), before);

        // The same bytes in new directories (a new runtime generation): a fresh lineage, the old one gone.
        let mut moved = first.clone();
        moved.node_directory_identity = real_directory_identity(&directory.path().join("other_node"));
        commit_adopted_provider_identity(&paths, moved.clone()).unwrap();
        let rebound = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_ne!(rebound.lineage_attempt_id, committed.lineage_attempt_id);
        assert_eq!(rebound.node_directory_identity, moved.node_directory_identity);
        assert_eq!(read(&paths, |document| Ok(document.lineages.len())).unwrap(), 1);
        assert!(load_provider_install_lineage(&paths).unwrap().is_none(), "adoption leaves no owner behind");

        // Changed bytes are refused and the committed identity stays.
        let mut changed = moved.clone();
        changed.provider_tree_sha256 = hex('7');
        assert!(message(commit_adopted_provider_identity(&paths, changed)).contains("conflicts with the authenticated destination bytes"));
        assert_eq!(load_provider_installed_identity(&paths).unwrap().unwrap(), rebound);

        // A live install owner blocks adoption.
        let attempt = uuid::Uuid::new_v4().to_string();
        let stage = paths.tools_dir().join(format!("youtube_po_provider_stage_{attempt}"));
        claim_provider_install_owner(&paths, &attempt, &stage, &hex('D'), &hex('c')).unwrap();
        let mut again = moved.clone();
        again.node_directory_identity = real_directory_identity(&directory.path().join("third_node"));
        assert!(message(commit_adopted_provider_identity(&paths, again)).contains("active or unresolved install lineage"));
        abort_prepublication_provider_install(&paths, &attempt).unwrap();
        assert!(load_provider_install_lineage(&paths).unwrap().is_none());
    }

    #[test]
    fn wp0354_install_attempt_claims_seals_publishes_commits_and_releases_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("runtime"));
        let attempt = uuid::Uuid::new_v4().to_string();
        let stage = paths.tools_dir().join(format!("youtube_po_provider_stage_{attempt}"));
        let (digest, nonce) = (hex('D'), random_provider_authority_nonce());
        assert!(message(claim_provider_install_owner(&paths, &attempt, &stage, &digest, "short")).contains("nonce is invalid"));
        assert!(message(claim_provider_install_owner(&paths, &attempt, &paths.tools_dir().join("elsewhere"), &digest, &nonce))
            .contains("invalid staging root"));
        claim_provider_install_owner(&paths, &attempt, &stage, &digest, &nonce).unwrap();
        // The same attempt may claim again while prepared; another attempt may not.
        claim_provider_install_owner(&paths, &attempt, &stage, &digest, &nonce).unwrap();
        let other = uuid::Uuid::new_v4().to_string();
        let other_stage = paths.tools_dir().join(format!("youtube_po_provider_stage_{other}"));
        assert!(message(claim_provider_install_owner(&paths, &other, &other_stage, &digest, &random_provider_authority_nonce()))
            .contains("already owned by active attempt"));
        assert!(message(persist_provider_install_lineage(&paths, &other, &other_stage, "prepared")).contains("non-owner attempt"));

        // Publication cannot start before the seal, and no step may be skipped.
        assert!(message(persist_provider_install_lineage(&paths, &attempt, &stage, "node_publish_intent"))
            .contains("requires generation, sealed token"));
        assert!(message(persist_provider_install_lineage(&paths, &attempt, &stage, "bogus")).contains("invalid phase"));
        let (node, provider) = (real_directory_identity(&stage.join("node")), real_directory_identity(&stage.join("provider")));
        seal_provider_install_lineage(&paths, &attempt, &stage, &digest, &node, &provider, &hex('1'), &hex('2')).unwrap();
        assert!(message(seal_provider_install_lineage(&paths, &attempt, &stage, &digest, &node, &provider, &hex('3'), &hex('2')))
            .contains("could not be sealed"));
        assert!(message(persist_provider_install_lineage(&paths, &attempt, &stage, "node_published"))
            .contains("phase/root transition was rejected"));
        assert!(message(commit_provider_installed_identity(&paths, &attempt, &stage)).contains("lost its publication lineage"));
        persist_provider_install_lineage(&paths, &attempt, &stage, "prepared").unwrap();
        for phase in &PHASES[1..5] {
            persist_provider_install_lineage(&paths, &attempt, &stage, phase).unwrap();
            assert_eq!(load_provider_install_lineage(&paths).unwrap().unwrap().phase, *phase);
            assert!(message(claim_provider_install_owner(&paths, &attempt, &stage, &digest, &nonce))
                .contains("cannot be re-claimed after publication began"));
            assert!(message(abort_prepublication_provider_install(&paths, &attempt)).contains("non-prepared or foreign owner"));
        }
        assert!(message(release_provider_install_owner(&paths, &attempt)).contains("lost its exact lineage"));
        let receipt_failure = commit_provider_installed_identity_with_receipt(&paths, &attempt, &stage, |_, _, _| {
            Err(EngineError::InstallFailed("receipt write failed".into()))
        }).unwrap();
        assert_eq!(receipt_failure, ProviderIdentityCommitOutcome { committed: true, receipt_written: false });
        let identity = load_provider_installed_identity(&paths).unwrap().unwrap();
        assert_eq!((identity.lineage_attempt_id.as_str(), identity.commit_nonce.as_str()), (attempt.as_str(), nonce.as_str()));
        require_exact_committed_provider_identity_lineage(&paths, &identity).unwrap();
        assert!(message(delete_provider_install_lineage(&paths, &attempt)).contains("cannot be deleted while referenced"));
        let owned = load_provider_install_lineage(&paths).unwrap().unwrap();
        assert_eq!((owned.phase.as_str(), owned.owner_pid), ("committed", std::process::id()));
        release_provider_install_owner(&paths, &attempt).unwrap();
        assert!(load_provider_install_lineage(&paths).unwrap().is_none());
        assert_eq!(load_provider_installed_identity(&paths).unwrap().unwrap(), identity);
    }

    #[test]
    fn wp0354_prepublication_abort_releases_the_owner_for_an_immediate_retry() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("runtime"));
        for _ in 0..2 {
            let attempt = uuid::Uuid::new_v4().to_string();
            let stage = paths.tools_dir().join(format!("youtube_po_provider_stage_{attempt}"));
            claim_provider_install_owner(&paths, &attempt, &stage, &hex('D'), &random_provider_authority_nonce()).unwrap();
            std::fs::create_dir_all(stage.join("node")).unwrap();
            assert!(provider_install_attempt_receipt_path(&paths).exists());
            abort_prepublication_provider_install(&paths, &attempt).unwrap();
            assert!(!stage.exists() && !provider_install_attempt_receipt_path(&paths).exists());
            assert!(load_provider_install_lineage(&paths).unwrap().is_none());
            // Aborting an attempt that owns nothing is a no-op.
            abort_prepublication_provider_install(&paths, &attempt).unwrap();
        }
        assert_eq!(read(&paths, |document| Ok(document.lineages.len())).unwrap(), 0);
    }
}
