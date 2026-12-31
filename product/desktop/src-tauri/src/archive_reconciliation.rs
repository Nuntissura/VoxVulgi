#[tauri::command]
async fn library_archive_reconciliation(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    category: library::ArchiveReconciliationCategory,
    evidence: Option<library::ArchiveEvidenceFiles>,
    offset: usize,
    limit: usize,
) -> Result<library::ArchiveReconciliationPage, String> {
    let timer = super::InvokeTimer::start(paths.inner().clone(), "library_archive_reconciliation");
    let paths = paths.inner().clone();
    measured_store(&timer, state, "store_request", move |store| {
        store.desktop_archive_reconciliation(&paths, category, evidence.as_ref(), offset, limit)
    })
    .await
}

#[tauri::command]
async fn library_archive_recover_membership(
    state: State<'_, Arc<SurrealTrial>>,
    paths: State<'_, AppPaths>,
    request: library::ArchiveRecoveryRequest,
) -> Result<library::ArchiveRecoveryReceipt, String> {
    let timer =
        super::InvokeTimer::start(paths.inner().clone(), "library_archive_recover_membership");
    let paths = paths.inner().clone();
    measured_store(&timer, state, "store_request", move |store| {
        store.desktop_archive_recover_membership(&paths, &request)
    })
    .await
}
