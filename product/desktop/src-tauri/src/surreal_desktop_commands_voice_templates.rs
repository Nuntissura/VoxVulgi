// WP-0353 command parity (voice_templates). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.

#[tauri::command]
async fn voice_cast_packs_get(
    state: State<'_, Arc<SurrealTrial>>, pack_id: String,
) -> Result<voxvulgi_engine::voice_cast_packs::VoiceCastPackDetail, String> {
    query_store(state, move |store| store.desktop_voice_cast_packs_get(&pack_id)).await
}

#[tauri::command]
async fn voice_templates_create_from_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String, name: String,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_templates_create_from_item(&paths, &item_id, &name)).await
}

#[tauri::command]
async fn voice_templates_update_speaker(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String, speaker_key: String,
    update: voxvulgi_engine::voice_templates::VoiceTemplateSpeakerUpdate,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_templates_update_speaker(&paths, &template_id, &speaker_key, update)
    }).await
}

#[tauri::command]
async fn voice_templates_delete(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String,
) -> Result<(), String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_templates_delete(&paths, &template_id)).await
}

#[tauri::command]
async fn voice_templates_add_reference(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String, speaker_key: String,
    source_path: String, label: Option<String>,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_templates_add_reference(&paths, &template_id, &speaker_key, &source_path, label)
    }).await
}

#[tauri::command]
async fn voice_templates_remove_reference(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String, speaker_key: String,
    reference_id: String,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_templates_remove_reference(&paths, &template_id, &speaker_key, &reference_id)
    }).await
}

#[tauri::command]
async fn voice_templates_apply_to_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String, template_id: String,
    mappings: Vec<voxvulgi_engine::voice_templates::VoiceTemplateApplyMapping>, seed_voice_plan: bool,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_templates_apply_to_item(&paths, &item_id, &template_id, &mappings, seed_voice_plan)
    }).await
}

#[tauri::command]
async fn voice_templates_clear_voice_plan_default(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_templates_set_voice_plan_default(&paths, &template_id, None)
    }).await
}

#[tauri::command]
async fn voice_templates_promote_benchmark_candidate_default(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String, item_id: String,
    track_id: String, goal: Option<String>, candidate_id: String,
) -> Result<voxvulgi_engine::voice_templates::VoiceTemplateDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_templates_promote_benchmark_candidate_default(
        &paths, &template_id, &item_id, &track_id, goal.as_deref(), &candidate_id,
    )).await
}

#[tauri::command]
async fn voice_cast_packs_create_from_template(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, template_id: String, name: String,
) -> Result<voxvulgi_engine::voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_cast_packs_create_from_template(&paths, &template_id, &name)
    }).await
}

#[tauri::command]
async fn voice_cast_packs_update(
    state: State<'_, Arc<SurrealTrial>>, pack_id: String, name: String,
) -> Result<voxvulgi_engine::voice_cast_packs::VoiceCastPackDetail, String> {
    query_store(state, move |store| store.desktop_voice_cast_packs_update(&pack_id, &name)).await
}

#[tauri::command]
async fn voice_cast_packs_delete(state: State<'_, Arc<SurrealTrial>>, pack_id: String) -> Result<(), String> {
    query_store(state, move |store| store.desktop_voice_cast_packs_delete(&pack_id)).await
}

#[tauri::command]
async fn voice_cast_packs_apply_to_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String, pack_id: String,
    mappings: Vec<voxvulgi_engine::voice_cast_packs::VoiceCastPackApplyMapping>, seed_voice_plan: bool,
) -> Result<Vec<speakers::ItemSpeakerSetting>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_cast_packs_apply_to_item(&paths, &item_id, &pack_id, &mappings, seed_voice_plan)
    }).await
}

#[tauri::command]
async fn voice_cast_packs_clear_voice_plan_default(
    state: State<'_, Arc<SurrealTrial>>, pack_id: String,
) -> Result<voxvulgi_engine::voice_cast_packs::VoiceCastPackDetail, String> {
    query_store(state, move |store| store.desktop_voice_cast_packs_set_voice_plan_default(&pack_id, None)).await
}

#[tauri::command]
async fn voice_cast_packs_promote_benchmark_candidate_default(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, pack_id: String, item_id: String,
    track_id: String, goal: Option<String>, candidate_id: String,
) -> Result<voxvulgi_engine::voice_cast_packs::VoiceCastPackDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_cast_packs_promote_benchmark_candidate_default(
        &paths, &pack_id, &item_id, &track_id, goal.as_deref(), &candidate_id,
    )).await
}

#[tauri::command]
async fn jobs_enqueue_localization_batch_v1(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, app: tauri::AppHandle,
    request: jobs::LocalizationBatchRequest,
) -> Result<jobs::LocalizationBatchQueueSummary, String> {
    let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
    let paths = paths.inner().clone();
    let summary = query_store(state, move |store| store.desktop_enqueue_localization_batch(&paths, request)).await;
    // A batch that fails on a later item has already queued the runs of the items before it.
    queue.workers.wake();
    summary
}
