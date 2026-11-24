// WP-0353 command parity (root_rebind). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.
//
// Each command queues its work on the shared root rebind executor, as the SQLite commands do,
// and returns the queued task ticket. `root_rebind_task_status`, `root_rebind_task_cancel` and
// `root_rebind_status` stay the SQLite build's own commands: they read that executor's task
// registry and the receipts folder, which these commands write.

#[tauri::command]
fn root_rebind_dry_run(
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    from_root: String,
) -> Result<voxvulgi_engine::root_rebind::RootRebindTaskStatus, String> {
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    let from_root = from_root.trim().to_string();
    voxvulgi_engine::root_rebind::submit_root_rebind_task("dry_run", move || {
        store.desktop_root_rebind_dry_run(&paths, &from_root)
    })
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_prepare(
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    from_root: String,
    to_root: String,
    evidence: Vec<voxvulgi_engine::root_rebind::RootIdentityEvidence>,
) -> Result<voxvulgi_engine::root_rebind::RootRebindTaskStatus, String> {
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    let from_root = from_root.trim().to_string();
    let to_root = to_root.trim().to_string();
    voxvulgi_engine::root_rebind::submit_root_rebind_task_cancellable("prepare", move |cancellation| {
        store.desktop_root_rebind_prepare(&paths, &from_root, Path::new(&to_root), &evidence, &cancellation)
    })
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_apply(
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    receipt_id: String,
    confirmation: String,
) -> Result<voxvulgi_engine::root_rebind::RootRebindTaskStatus, String> {
    let receipt_id = receipt_id.trim().to_string();
    if confirmation.trim() != format!("APPLY:{receipt_id}") {
        return Err(format!(
            "root rebind apply requires confirmation APPLY:{receipt_id}"
        ));
    }
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    voxvulgi_engine::root_rebind::submit_root_rebind_task_cancellable("apply", move |cancellation| {
        store.desktop_root_rebind_apply(&paths, &receipt_id, &cancellation)
    })
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_rollback(
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    receipt_id: String,
    confirmation: String,
) -> Result<voxvulgi_engine::root_rebind::RootRebindTaskStatus, String> {
    let receipt_id = receipt_id.trim().to_string();
    if confirmation.trim() != format!("ROLLBACK:{receipt_id}") {
        return Err(format!(
            "root rebind rollback requires confirmation ROLLBACK:{receipt_id}"
        ));
    }
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    voxvulgi_engine::root_rebind::submit_root_rebind_task("rollback", move || {
        store.desktop_root_rebind_rollback(&paths, &receipt_id)
    })
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn root_rebind_recover(
    store: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
) -> Result<voxvulgi_engine::root_rebind::RootRebindTaskStatus, String> {
    let (store, paths) = (Arc::clone(&store), paths.inner().clone());
    voxvulgi_engine::root_rebind::submit_root_rebind_task("recover", move || {
        store.desktop_root_rebind_recover(&paths)
    })
    .map_err(|error| error.to_string())
}

/// The SQLite desktop queues this recovery once at startup, after database readiness and only
/// when background work runs (never in headless mode). Call it from the SurrealDB startup at
/// the same point to keep that behaviour.
fn root_rebind_queue_startup_recovery(store: Arc<SurrealTrial>, paths: AppPaths) {
    let reconcile_paths = paths.clone();
    let queued = voxvulgi_engine::root_rebind::submit_root_rebind_task("startup_recover", move || {
        let outcome = store.desktop_root_rebind_recover(&reconcile_paths);
        match &outcome {
            Ok(receipts) if !receipts.is_empty() => {
                let (skipped, reconciled): (Vec<_>, Vec<_>) =
                    receipts.iter().partition(|receipt| receipt["recovery"] == "skipped");
                if !reconciled.is_empty() {
                    super::append_diagnostics_trace_row_best_effort(
                        &reconcile_paths,
                        "root_rebind_startup_reconciled",
                        serde_json::json!({
                            "receipt_ids": reconciled.iter().map(|receipt| receipt["id"].clone()).collect::<Vec<_>>(),
                            "receipt_count": reconciled.len(),
                        }),
                        "info",
                    );
                }
                for receipt in skipped {
                    super::append_diagnostics_trace_row_best_effort(
                        &reconcile_paths,
                        "root_rebind_startup_reconcile_skipped",
                        serde_json::json!({ "receipt_id": receipt["id"], "reason": receipt["recovery_reason"] }),
                        "warn",
                    );
                }
            }
            Ok(_) => {}
            Err(error) => {
                super::append_diagnostics_trace_row_best_effort(
                    &reconcile_paths,
                    "root_rebind_startup_reconcile_failed",
                    serde_json::json!({ "error": error.to_string() }),
                    "warn",
                );
            }
        }
        outcome
    });
    match queued {
        Ok(ticket) => super::append_diagnostics_trace_row_best_effort(
            &paths,
            "root_rebind_startup_reconcile_queued",
            serde_json::json!({ "task_id": ticket.task_id, "state": ticket.state }),
            "info",
        ),
        Err(error) => super::append_diagnostics_trace_row_best_effort(
            &paths,
            "root_rebind_startup_reconcile_queue_failed",
            serde_json::json!({ "error": error.to_string() }),
            "warn",
        ),
    };
}
