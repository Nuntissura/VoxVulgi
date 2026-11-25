//! The YouTube download helper installer (WP-0354 R5, seam S6).
//!
//! `install_youtube_po_provider` and its helpers are the SQLite build's own, restored from
//! 5a1d555 (`tools_sqlite.rs` and the parts of `tools.rs` removed with it). The download sources,
//! the pins and every hash check are unchanged. The only difference is where the install
//! attempt's ownership and committed lineage are recorded: the JSON lineage file of
//! `tools_provider_lineage.rs` instead of the SQLite tables.
use super::lineage::*;
use super::*;

fn patch_po_provider_for_localhost(server_dir: &Path) -> Result<()> {
    let package_path = server_dir.join("package.json");
    let mut package: serde_json::Value = serde_json::from_slice(&std::fs::read(&package_path)?)?;
    package["allowScripts"] = serde_json::json!({
        "canvas@3.2.3": true,
        "@swc/core@1.15.47": false,
    });
    std::fs::write(
        &package_path,
        format!("{}\n", serde_json::to_string_pretty(&package)?),
    )?;

    let main_path = server_dir.join("src").join("main.ts");
    let source = std::fs::read_to_string(&main_path)?;
    let block_start = source
        .find("const httpServer = express();")
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "provider server entrypoint shape changed before localhost patch".to_string(),
            )
        })?;
    let listen_start = source[block_start..]
        .find("httpServer\n    .listen(")
        .map(|index| block_start + index)
        .ok_or_else(|| EngineError::InstallFailed("provider listen block missing".to_string()))?;
    let route_start = source[listen_start..]
        .find("\nconst sessionManager")
        .map(|index| listen_start + index)
        .ok_or_else(|| EngineError::InstallFailed("provider route boundary missing".to_string()))?;
    let mut patched = String::with_capacity(source.len());
    patched.push_str(&source[..listen_start]);
    patched.push_str(
        "httpServer.listen(\n    { host: \"127.0.0.1\", port: PORT_NUMBER },\n    (err) => {\n        if (err) throw err;\n        console.log(`Started POT server (v${VERSION}) on address 127.0.0.1:${PORT_NUMBER}`);\n    },\n);\n",
    );
    patched.push_str(&source[route_start..]);
    if patched.contains("host: \"::\"") || patched.contains("host: \"0.0.0.0\"") {
        return Err(EngineError::InstallFailed(
            "provider localhost hardening left a wildcard bind".to_string(),
        ));
    }
    std::fs::write(main_path, patched)?;
    if !provider_lifecycle_allowlist_is_exact(&package) {
        return Err(EngineError::InstallFailed(
            "provider lifecycle-script allowlist is not exact".to_string(),
        ));
    }
    Ok(())
}


#[cfg(windows)]
fn install_provider_canvas_prebuilt(archive: &Path, server_dir: &Path) -> Result<()> {
    let canvas_dir = server_dir.join("node_modules").join("canvas");
    if !canvas_dir.is_dir() {
        return Err(EngineError::InstallFailed(
            "provider npm install did not create node_modules/canvas before prebuilt extraction"
                .to_string(),
        ));
    }

    let members = require_success(
        crate::cmd::command("tar.exe")
            .args(["-tzf"])
            .arg(archive)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider canvas archive listing failed to start: {error}"
                ))
            })?,
        "provider canvas archive listing",
    )?;
    let member_names = String::from_utf8(members.stdout).map_err(|error| {
        EngineError::InstallFailed(format!(
            "provider canvas archive member list is not UTF-8: {error}"
        ))
    })?;
    let mut member_count = 0_usize;
    for raw_name in member_names.lines() {
        let name = raw_name.trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        member_count += 1;
        if name.contains('\\') || name.contains(':') {
            return Err(EngineError::InstallFailed(format!(
                "provider canvas archive contains an unsafe member path: {raw_name:?}"
            )));
        }
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(std::path::Component::Normal(first)) if first == "build")
            || components.any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(EngineError::InstallFailed(format!(
                "provider canvas archive member must be a relative build/... path: {raw_name:?}"
            )));
        }
    }
    if member_count == 0 {
        return Err(EngineError::InstallFailed(
            "provider canvas archive contains no members".to_string(),
        ));
    }

    let verbose = require_success(
        crate::cmd::command("tar.exe")
            .args(["-tvzf"])
            .arg(archive)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider canvas archive type listing failed to start: {error}"
                ))
            })?,
        "provider canvas archive type listing",
    )?;
    let verbose_listing = String::from_utf8_lossy(&verbose.stdout);
    let type_count = verbose_listing
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.as_bytes().first().copied().unwrap_or_default())
        .try_fold(0_usize, |count, kind| {
            if matches!(kind, b'-' | b'd') {
                Ok(count + 1)
            } else {
                Err(EngineError::InstallFailed(format!(
                    "provider canvas archive contains a non-file/non-directory member type: {}",
                    kind as char
                )))
            }
        })?;
    if type_count != member_count {
        return Err(EngineError::InstallFailed(
            "provider canvas archive member/type listings disagree".to_string(),
        ));
    }

    require_success(
        crate::cmd::command("tar.exe")
            .args(["-xzf"])
            .arg(archive)
            .arg("-C")
            .arg(&canvas_dir)
            .owned_output()
            .map_err(|error| {
                EngineError::InstallFailed(format!(
                    "provider canvas prebuilt extraction failed to start: {error}"
                ))
            })?,
        "provider canvas prebuilt extraction",
    )?;
    if !canvas_dir.join("build").is_dir() {
        return Err(EngineError::InstallFailed(
            "provider canvas prebuilt archive did not materialize node_modules/canvas/build"
                .to_string(),
        ));
    }
    Ok(())
}


fn require_success(output: std::process::Output, label: &str) -> Result<std::process::Output> {
    if output.status.success() {
        return Ok(output);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(EngineError::InstallFailed(format!(
        "{label} failed (code={:?}): {}{}",
        output.status.code(),
        stdout.trim(),
        if stderr.trim().is_empty() {
            String::new()
        } else {
            format!("; {}", stderr.trim())
        }
    )))
}


struct ProviderInstallOperationGuard {
    paths: AppPaths,
    attempt_id: String,
    armed: bool,
}

struct ManagedProviderReplacementGuard {
    final_node: PathBuf,
    final_provider: PathBuf,
    archived_node: PathBuf,
    archived_provider: PathBuf,
    armed: bool,
}

impl ManagedProviderReplacementGuard {
    fn preserve_archive(mut self) {
        self.armed = false;
    }
}

impl Drop for ManagedProviderReplacementGuard {
    fn drop(&mut self) {
        if !self.armed || self.final_node.exists() || self.final_provider.exists() {
            return;
        }
        if self.archived_node.exists() && self.archived_provider.exists() {
            if std::fs::rename(&self.archived_node, &self.final_node).is_ok()
                && std::fs::rename(&self.archived_provider, &self.final_provider).is_err()
            {
                // Do not leave a half-restored managed runtime. Returning Node to its
                // authenticated archive preserves the all-or-nothing recovery boundary.
                let _ = std::fs::rename(&self.final_node, &self.archived_node);
            }
        }
    }
}

impl ProviderInstallOperationGuard {
    fn new(paths: &AppPaths, attempt_id: &str) -> Self {
        Self {
            paths: paths.clone(),
            attempt_id: attempt_id.to_string(),
            armed: true,
        }
    }

    fn preserve_for_crash_recovery(&mut self) {
        self.armed = false;
    }
}

fn enter_durable_provider_publication<F>(
    operation_guard: &mut ProviderInstallOperationGuard,
    persist_node_publish_intent: F,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    persist_node_publish_intent()?;
    operation_guard.preserve_for_crash_recovery();
    Ok(())
}

impl Drop for ProviderInstallOperationGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = abort_prepublication_provider_install(&self.paths, &self.attempt_id);
        }
    }
}


pub(super) fn write_provider_install_attempt_receipt(
    paths: &AppPaths,
    attempt_id: &str,
    stage_root: &Path,
    phase: &str,
) -> Result<()> {
    crate::persistence::atomic_write_text(
        &provider_install_attempt_receipt_path(paths),
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&ProviderInstallAttemptReceipt {
                attempt_id: attempt_id.to_string(),
                stage_root: stage_root.to_path_buf(),
                phase: phase.to_string(),
            })?
        ),
    )?;
    Ok(())
}

fn write_provider_ownership_marker(
    dir: &Path,
    attempt_id: &str,
    ownership_token: &str,
) -> Result<()> {
    crate::persistence::atomic_write_text(
        &provider_attempt_marker(dir),
        &serde_json::to_string(&ProviderInstallOwnershipMarker {
            schema_version: 2,
            attempt_id: attempt_id.to_string(),
            ownership_token: ownership_token.to_string(),
        })?,
    )?;
    Ok(())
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
            adopt_embedded_complete_provider_payload_with_progress(paths, None)?;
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
    // The lineage-file singleton is acquired before staging or network work and remains the durable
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
                        "provider identity commit did not reach its terminal lineage state".to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The SQLite build's `exact_pinned_provider_install_is_audited_built_and_runnable`, on the
    /// file lineage. It downloads only what the installer itself downloads (pinned, hash-checked)
    /// into a fresh folder named by `VOXVULGI_PROVIDER_INSTALL_PROBE_ROOT`, so it is ignored by
    /// default. With `VOXVULGI_PROVIDER_PROBE_WITH_YTDLP` it also installs the pinned yt-dlp and
    /// Deno, which makes the folder usable as a scratch runtime for an app-boundary download.
    #[cfg(windows)]
    #[test]
    #[ignore = "WP-0354 R5 exact pinned provider install proof (network: the installer's own pinned sources)"]
    fn exact_pinned_provider_install_is_audited_built_and_runnable() {
        let root = std::env::var_os("VOXVULGI_PROVIDER_INSTALL_PROBE_ROOT")
            .map(PathBuf::from)
            .expect("set VOXVULGI_PROVIDER_INSTALL_PROBE_ROOT to an empty disposable path");
        // `VOXVULGI_PROVIDER_PROBE_REUSE` verifies a root an earlier run of this test installed
        // instead of installing again.
        let reuse = std::env::var_os("VOXVULGI_PROVIDER_PROBE_REUSE").is_some();
        assert!(reuse || !root.exists(), "probe root must be fresh");
        let paths = AppPaths::new(root.clone());
        let status = if reuse {
            verify_youtube_po_provider_node_modules(&paths).expect("verification of the earlier install")
        } else {
            assert!(load_provider_installed_identity(&paths).unwrap().is_none());
            let started = std::time::Instant::now();
            let status = install_youtube_po_provider(&paths).expect("exact provider install");
            eprintln!("provider install took {:?}", started.elapsed());
            status
        };
        assert!(status.installed);
        assert!(status.security_audit_passed);
        let manifest = pinned_dependency_manifest::manifest();
        assert_eq!(status.node_version.as_deref(), Some(format!("v{}", manifest.node_windows.version).as_str()));
        assert_eq!(status.npm_version.as_deref(), Some(manifest.node_windows.npm_version.as_str()));
        assert_eq!(status.provider_version, manifest.youtube_po_provider.version);
        eprintln!(
            "provider_server_entrypoint_sha256={}",
            status.server_entrypoint_sha256_hex.as_deref().expect("built entrypoint hash")
        );

        // The lineage file holds exactly the committed install: no owner, one committed lineage,
        // and the installed identity bound to it; the attempt receipt and stage folder are gone.
        let identity = load_provider_installed_identity(&paths).unwrap().expect("installed identity");
        require_exact_committed_provider_identity_lineage(&paths, &identity).unwrap();
        assert!(load_provider_install_lineage(&paths).unwrap().is_none(), "the owner is released after the commit");
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(provider_install_lineage_path(&paths)).unwrap()).unwrap();
        assert_eq!(stored["lineages"].as_array().unwrap().len(), 1);
        assert_eq!(stored["lineages"][0]["phase"], "committed");
        assert!(!provider_install_attempt_receipt_path(&paths).exists());
        let leftovers: Vec<_> = std::fs::read_dir(paths.tools_dir()).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("youtube_po_provider_stage_")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        let runtime = ensure_youtube_po_provider(&paths).expect("localhost provider runtime");
        assert!(runtime.healthy);
        assert!(!paths.youtube_po_provider_server_dir().join("tsconfig.tsbuildinfo").exists());
        assert!(!paths.youtube_po_provider_server_dir().join(".npm_cache").exists());
        shutdown_youtube_po_provider();

        // A second process start finds the committed install and verifies it without reinstalling.
        let verified = verify_youtube_po_provider_node_modules(&paths).expect("verification of the committed install");
        assert!(verified.installed);
        assert_eq!(load_provider_installed_identity(&paths).unwrap().unwrap(), identity);

        if std::env::var_os("VOXVULGI_PROVIDER_PROBE_WITH_YTDLP").is_some() {
            let ytdlp = install_ytdlp_tools(&paths).expect("pinned yt-dlp");
            assert!(ytdlp.available, "{ytdlp:?}");
            assert!(install_js_runtime_tools(&paths).expect("pinned Deno").bundled_deno_installed);
        }
        if std::env::var_os("VOXVULGI_KEEP_PROVIDER_PROBE").is_none() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}
