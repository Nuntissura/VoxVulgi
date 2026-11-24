// WP-0353 command parity (voice_library). `include!`d into `surreal_desktop_mode.rs`; see the note in
// `surreal_desktop_commands.rs` for why these are private functions of that module.

fn voice_library_required_key(
    snake: Option<String>, camel: Option<String>, name: &str,
) -> Result<String, String> {
    snake.or(camel).map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing required key {name}"))
}

#[tauri::command]
async fn voice_library_suggest_for_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, item_id: String, kind: Option<String>,
) -> Result<Vec<voice_library::VoiceLibrarySuggestion>, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_library_suggest_for_item(&paths, &item_id, kind.as_deref())
    }).await
}

#[tauri::command]
async fn voice_library_create(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    kind: String, name: String, description: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_create(&paths, &kind, &name, description)).await
}

#[tauri::command]
async fn voice_library_create_from_item_speaker(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: String, speaker_key: String, kind: String, name: String, description: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_library_create_from_item_speaker(&paths, &item_id, &speaker_key, &kind, &name, description)
    }).await
}

#[tauri::command]
async fn voice_library_update(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    profile_id: String, update: voice_library::VoiceLibraryProfileUpdate,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_update(&paths, &profile_id, update)).await
}

#[tauri::command]
async fn voice_library_add_reference(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    profile_id: String, source_path: String, label: Option<String>,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_library_add_reference(&paths, &profile_id, &source_path, label)
    }).await
}

#[tauri::command]
async fn voice_library_remove_reference(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, profile_id: String, reference_id: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_library_remove_reference(&paths, &profile_id, &reference_id)
    }).await
}

#[tauri::command]
async fn voice_library_apply_to_item(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: String, speaker_key: String, profile_id: String,
) -> Result<speakers::ItemSpeakerSetting, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_library_apply_to_item(&paths, &item_id, &speaker_key, &profile_id)
    }).await
}

#[tauri::command]
async fn voice_library_fork(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, profile_id: String, name: String,
) -> Result<voice_library::VoiceLibraryProfileDetail, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_fork(&paths, &profile_id, &name)).await
}

#[tauri::command]
async fn voice_library_delete(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>, profile_id: String,
) -> Result<(), String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_library_delete(&paths, &profile_id)).await
}

#[tauri::command]
async fn voice_reference_candidates_generate(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    request: voxvulgi_engine::voice_reference_candidates::VoiceReferenceCandidateGenerationRequest,
) -> Result<voxvulgi_engine::voice_reference_candidates::VoiceReferenceCandidateReport, String> {
    let paths = paths.inner().clone();
    query_store(state, move |store| store.desktop_voice_reference_candidates_generate(&paths, request)).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_candidates_apply(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, speaker_key: Option<String>, speakerKey: Option<String>,
    mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
    let item_id = voice_library_required_key(item_id, itemId, "itemId")?;
    let speaker_key = voice_library_required_key(speaker_key, speakerKey, "speakerKey")?;
    let mode = mode.unwrap_or_else(|| "append".to_string());
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_reference_candidates_apply(&paths, &item_id, &speaker_key, &mode)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_curation_generate(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, speaker_key: Option<String>, speakerKey: Option<String>,
) -> Result<voxvulgi_engine::voice_reference_curation::VoiceReferenceCurationReport, String> {
    let item_id = voice_library_required_key(item_id, itemId, "itemId")?;
    let speaker_key = voice_library_required_key(speaker_key, speakerKey, "speakerKey")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_reference_curation_generate(&paths, &item_id, &speaker_key)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn voice_reference_curation_apply(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, speaker_key: Option<String>, speakerKey: Option<String>,
    mode: Option<String>,
) -> Result<speakers::ItemSpeakerSetting, String> {
    let item_id = voice_library_required_key(item_id, itemId, "itemId")?;
    let speaker_key = voice_library_required_key(speaker_key, speakerKey, "speakerKey")?;
    let mode = mode.unwrap_or_else(|| "ranked".to_string());
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_reference_curation_apply(&paths, &item_id, &speaker_key, &mode)
    }).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn item_voice_plan_promote_recommendation(
    state: State<'_, Arc<SurrealTrial>>, item_id: Option<String>, itemId: Option<String>,
    recommendation: voxvulgi_engine::voice_backends::VoiceBackendRecommendation,
) -> Result<voice_plans::ItemVoicePlan, String> {
    let item_id = voice_library_required_key(item_id, itemId, "itemId")?;
    query_store(state, move |store| {
        store.desktop_voice_plan_promote_recommendation(&item_id, recommendation)
    }).await
}

#[tauri::command]
#[allow(non_snake_case, clippy::too_many_arguments)]
async fn item_voice_plan_promote_benchmark_candidate(
    state: State<'_, Arc<SurrealTrial>>, paths: State<'_, AppPaths>,
    item_id: Option<String>, itemId: Option<String>, track_id: Option<String>, trackId: Option<String>,
    goal: Option<String>, candidate_id: Option<String>, candidateId: Option<String>,
) -> Result<voice_plans::ItemVoicePlan, String> {
    let item_id = voice_library_required_key(item_id, itemId, "itemId")?;
    let track_id = voice_library_required_key(track_id, trackId, "trackId")?;
    let candidate_id = voice_library_required_key(candidate_id, candidateId, "candidateId")?;
    let paths = paths.inner().clone();
    query_store(state, move |store| {
        store.desktop_voice_plan_promote_benchmark_candidate(
            &paths, &item_id, &track_id, goal.as_deref(), &candidate_id,
        )
    }).await
}
