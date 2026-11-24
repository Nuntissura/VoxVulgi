---
file_id: wp-0354-mt-03-05-extraction-plan
file_kind: microtask_plan
updated_at: 2026-11-24
---

<topic id="extraction-plan" wp="WP-0354" status="draft" summary="Static-scan extraction plan for MT-03, MT-04 and MT-05; no cargo was run; the compiler is the final arbiter.">

# WP-0354 MT-03/04/05 extraction plan (read-only design)

## 0. How this was measured, and what that limits

- No cargo was run. Everything below comes from a static scan of the three source trees: comment/string-stripped text, brace-matched items, `use`/path resolution, and a call graph.
- The call graph follows bare calls, `mod::f()`, `Type::f()`, `Self::f()` and `self.f()`. It does not follow `.method()` on other receivers, trait objects, closures passed across modules, or macros.
- "CLEAN" therefore means "no `rusqlite` / `Connection` / `db::…` / `AppDatabase` / `params!` / `query_row` reference in the item or any resolved callee". The compiler is the final arbiter.
- `include!`d desktop files (`surreal_desktop_commands*.rs`, 15 files) were expanded into `surreal_desktop_mode.rs` before scanning.
- UNVERIFIED items are marked inline. In particular: exact cargo invocations, whether anything outside the three folders consumes `library-query`, and the interface of `governance/scripts/wp0354_path_identity.py` (existence only confirmed).

Full per-item scan output is in three harness session files (they may not persist):
- `C:\Users\Ilja Smets\.claude\projects\D--Projects-LLM-projects-VoxVulgi\6e3b47c2-4cec-4202-8ee0-990ad373ca6c\tool-results\bp5x1kgbn.txt` (every used item with closure size)
- `C:\Users\Ilja Smets\.claude\projects\D--Projects-LLM-projects-VoxVulgi\6e3b47c2-4cec-4202-8ee0-990ad373ca6c\tool-results\bfkfkqyhp.txt` (include-expanded usage, `root_rebind.rs` map, test census)
- `C:\Users\Ilja Smets\.claude\projects\D--Projects-LLM-projects-VoxVulgi\6e3b47c2-4cec-4202-8ee0-990ad373ca6c\tool-results\b4xu09v0z.txt` (per-file stats, desktop handlers)

## 1. Corrections to the brief

### 1.1 Import counts

Counts are the number of `surreal_*` files using each module. Engine counts include the two `jobs/surreal_*.rs` children, which use `super::`.

| Module | Brief | Engine files | Desktop files | Distinct items |
|---|---|---|---|---|
| jobs (with children) | 35 | 39 | 8 | 251 |
| library (with `library_query.rs`) | 20 | 26 | 6 | 32 |
| subtitle_tracks | 12 | 12 | 1 | 5 |
| subscriptions | 9 | 11 | 4 | 73 |
| video_libraries | 7 | 8 (one test-only) | 4 | 11 |
| root_rebind | 7 | 7 | 1 | 48 |
| diagnostics | 7 | 7 | 1 | 20 |
| speakers | 6 | 6 | 3 | 5 |
| voice_plans | 4 | 4 | 2 | 8 |
| tools | 4 | 6 | 4 | 42 |
| job_target_migration | 4 | 5 | 0 | 1 |
| db | 4 | 3 (one test-only) | 2 | 7 |

### 1.2 SQLite-bearing modules the brief did not list (also imported by `surreal_*`)

| Module | Engine + desktop files | Items |
|---|---|---|
| youtube_protection | 6 + 1 | 25 |
| provider_metadata | 4 + 1 | 8 |
| voice_reference_candidates | 3 + 1 | 10 |
| voice_library | 2 + 2 | 12 |
| voice_cast_packs | 2 + 2 | 5 |
| voice_templates | 2 + 2 | 8 |
| image_subscriptions | 2 + 1 | 4 |
| instagram_subscriptions | 2 + 1 | 5 |
| voice_benchmarks | 2 + 1 | 4 |
| media_cleanup | 1 + 1 | 29 |
| voice_reference_curation | 1 + 1 | 14 |
| subscription_thumbnails | 1 + 1 | 4 |
| tiktok_subscriptions | 1 + 1 | 3 |
| playlist_exclusions | 1 + 1 | 2 |
| localization_workspace_query | 1 + 1 | 1 |

Also reached through `jobs`/`library` children: `playlist_index.rs`, `jobs_search.rs`, `jobs_search_groups.rs`, `download_destination.rs`, `jobs_dub_render.rs`, `jobs_dub_media.rs`, `library_query.rs`.

### 1.3 Other corrections

- **`path_key` (`library.rs:2944`) is private.** No `surreal_*` file imports it. They reach it through `path_is_under_root` (`:2955`, 2 files) and `replace_root_prefix` (`:2961`, 1 file).
- **`library-query` exports three types used by SurrealDB code, not one.** `LibrarySearchMatchReason` (`search_reason.rs:10`, used by `hydration.rs:10`), plus `LibraryQueryOptions` (`lib.rs:12`) and `LibrarySelectionSnapshot` (`lib.rs:31`), re-exported at `engine/src/library_query.rs:4` and used as `library::…` by 3 and 2 surreal files. All three are plain serde types.
- **`agent_control.rs` ~170 is not a retired-switch branch.** It is `recent_attempts`, a direct `db::open_readonly` read. The only retired-switch branches are `lib.rs:4146`, `:10231`, `:13759` and `engine/src/diagnostics.rs:164`. There is a fifth flavour branch at `lib.rs:1713/1736-1747` in `handle_agent_request` (SurrealDB bridge route vs trial vs `agent_control::handle`).
- **Shared commands: 117, not ~105.** The SurrealDB handler list (`surreal_desktop_mode.rs:2326`) has 396 entries: 277 `self::`, 117 `super::`, 2 `ui_preferences::`. The SQLite list (`lib.rs:19670`) has 393. Every SQLite-list name is registered in the SurrealDB list. The SurrealDB list adds `config_tiktok_auth_clear`, `config_tiktok_auth_get`, `tiktok_auth_import_cookie_file`.
- **`EngineError::Database` in SurrealDB code** is at `surreal_parity_media_cleanup.rs:2114` and `:3109-3112` (confirmed). Two more surreal files name `rusqlite` in production code: `fourkvdp_import.rs:437-442` runs its own `legacy.prepare(...)`, and `identity_enrich.rs:314` takes `&rusqlite::Connection`.
- **Engine has no SurrealDB feature flag.** Only desktop has `surreal_trial_build` / `surreal_desktop_build`. "Both flavours" matters only for the desktop crate.

### 1.4 The finding that changes the approach

Almost everything the SurrealDB side imports is already SQLite-free. The real blockers are a short list of seams where shared code calls a SQLite function (section 4), not the imports themselves.

In `jobs.rs` the scan finds 842 non-test functions:
- 141 touch SQLite directly (12.8k lines) and 193 more only through callees (334 total, 20.7k lines);
- 374 clean functions reachable from SurrealDB code (10.6k lines);
- 327 clean functions not reachable from SurrealDB code (7.7k lines), which become dead after deletion.

## 2. Inventory per module

Format: `name@line`. All items in each "clean" list had no SQLite reference in the item or its resolved callees.

### 2.1 jobs (`jobs.rs` unless noted)

**Clean types and consts (107):**
AntiBotPacingSettings@22024, AsrLocalParams@1100, CleanupOutputDirClass@8204, CleanupOutputDirTargetInternal@8210, ClearFailedJobsForItemOptions@1037, ClearFailedJobsForItemSummary@1049, ClearTerminalJobsSearchSummary@398, CommandRunError@25315, CopiedRefreshCredential@4618, CurrentJobExecutionGuard@93, DEFAULT_INSTAGRAM_AUTH_PREFLIGHT_URL@4257, DEFAULT_RECURRING_JITTER_SECS@272, DEFAULT_RECURRING_MIN_INTERVAL_SECS@270, DEFAULT_TERMINAL_JOB_RETENTION_DAYS@255, DEFAULT_UPDATE_ALL_BATCH@282, DiarizationSpeakerCountRequest@1325, DiarizeLocalV1Output@1519, DiarizeLocalV1Params@1167, EXPERIMENTAL_VOICE_BACKEND_TIMEOUT_SECS@299, ExperimentalBackendBatchItemResult@1473, ExperimentalBackendBatchQueueSummary@1482, ExperimentalBackendBatchRequest@1459, FFMPEG_FILTER_TIMEOUT_SECS@311, ImportLocalParams@1077, InstagramAuthMutationReceipt@30208, InstagramAuthPreflightResult@352, InstagramEnumeratedItem@14028, InstagramProfileEnumeration@14009, JobAttemptInspectionRow@494, JobBatchDetail@516, JobCleanupFailure@996, JobCleanupOptions@982, JobCleanupPreview@972, JobCleanupSummary@1003, JobDetail@522, JobExportPayload@537, JobQueueControlState@953, JobRow@883 (24 files), JobRuntimeSettings@1958, JobStatus@558 (9 files), JobTitleBackfillSummary@530, JobTitleCandidate@7488, JobTrack@642, JobTrackRuntimeRow@2033, JobTrackRuntimeSettings@1966, JobTrackStatusTotals@2019, JobTracksRuntimeSnapshot@2069, JobsOverviewCounts@917, JobsOverviewSnapshot@927, JobsTrackActivityPage@941, LocalizationBatchItemResult@1394, LocalizationBatchQueueSummary@1404, LocalizationBatchRequest@1382, LocalizationPipelineOptions@1358, LocalizationQcInput@34334, LocalizationRunQueueSummary@1426, LocalizationRunRequest@1411, MAX_RECURRING_JITTER_SECS@273, MAX_RECURRING_MIN_INTERVAL_SECS@271, MAX_TERMINAL_JOB_RETENTION_DAYS@256, MAX_UPDATE_ALL_BATCH@283, META_KEY_JOBS_MAX_CONCURRENCY@189, META_KEY_RECURRING_JITTER_SECS@262, META_KEY_RECURRING_MIN_INTERVAL_SECS@261, META_KEY_TERMINAL_JOB_RETENTION_DAYS@252, META_KEY_UPDATE_ALL_BATCH@263, ManagedOutputGuard@28601, ManualDeletedRedownloadReceipt@3918, ManualDeletedRedownloadResult@3909, NetscapeCookieRecord@23791, NormalizedDiarizationSpeakerCount@1350, OrphanedRunningJobRecoveryReceipt@964, OrphanedRunningJobRecoveryRow@958, PURGEABLE_TERMINAL_JOB_TYPES@233, PYTHON_MODEL_JOB_TIMEOUT_SECS@308, PlaylistRestoreReceipt@5088, PlaylistRestoreResult@5081, PlaylistRestoreSelection@5075, PurgeTerminalHistoryCountRow@1018, PurgeTerminalHistoryReceipt@1028, RetryBatchFailedSummary@405, SelectedDownloadStartReceipt@7841, SelectedDownloadSubmissionReceipt@7796, SpeakerRenderSettings@33997, SurrealInstalledSingleSettings@29558, SurrealYoutubeJobCookies@4585, SurrealYoutubeSavedAuth@4494, TranslateLocalParams@1128, TrialAssetKind@28103, TrialYtDlpProvider@29440, VoiceAbPreviewQueueSummary@1511, VoiceAbPreviewRequest@1491, VoiceAudioStats@1793, YT_DLP_EXPAND_TIMEOUT_SECS@284, YoutubeAuthPreflightResult@341, YoutubeProtectionHistoryExportReceipt@22234, YoutubeProtectionSnapshotProjection@22171, YoutubeProtectionStatus@22162, YoutubeQueueIdentityBackupReceipt@430, YoutubeQueueIdentityReconcileCandidate@420, YoutubeQueueIdentityReconcileSummary@441, YoutubeSharedGateSnapshot@2050, YtDlpDestination@29423.
In children: IsolatedMux@jobs_dub_media.rs:183, IsolatedMuxResult@:173, IsolatedVoiceRender@jobs_dub_render.rs:15, JobSearchPage@jobs_search.rs:7, JobGroupPage@jobs_search_groups.rs:29, JobGroupMember@:37, BlankJobGroups@:59, HeldIndexItem@playlist_index.rs:7, TrialIndexProgress@playlist_index.rs:377, TiktokAuthStatus@jobs/surreal_tiktok.rs:15.

**Clean functions:**
add_job_track_status_total@21868, apply_job_target_titles@7578, apply_speaker_overrides@34031, assign_diarization_speakers@3155, authorize_desktop_download_retry@9447, browser_cookie_source_for_request@24892, build_batch_health@9996, build_job_attempt_rows@9888, build_localization_qc_report@34354, build_youtube_browser_auth_preflight_args@25207, canonical_tts_backend_id@32933, classify_provider_failure@14065, cleanup_output_targets_for_ui@22995, clear_dir_entries@23041, clear_dir_entries_detailed@23065, collect_output_dir_targets@23196, collect_voice_qc_with_settings@34601, configured_global_job_limit@21827, configured_job_track_limit@21842, copied_youtube_refresh_child_params@26686, copied_youtube_refresh_preset@26675, count_dir_entries@23182, count_job_log_files@23169, csv_escape@10327, direct_download_fallback_error@21790, direct_download_url_from_params_json@6815, durable_job_track_label@777, empty_transcript_error_message@2959, empty_transcript_reason@2949, format_netscape_cookie_records@23901, format_yyyymmdd_hhmmss_utc@8632, import_path_match_key@2090, instagram_asset_source_url@13991, instagram_auth_snapshot_with@30584, instagram_username_from_url@24725, is_instagram_url@24699, job_canonical_key@9724, job_log_retention_policy@543, job_title_identities@7490, kokoro_pinned_snapshot_args@32962, load_isolated_qc_manifest@34344, localization_output_mode@3089, log_line@23302, netscape_cookie_text_to_records@24004, normalize_auth_cookie@23619, normalize_auth_cookie_inline@23623, normalize_browser_cookie_source@24878, normalize_copied_youtube_auth_cookie@23675, normalize_diarization_speaker_count@3108, normalize_direct_url@24610, normalize_experimental_backend_batch_backend_ids@33649, normalize_lang_tag@32832, normalize_localization_batch_item_ids@33619, normalize_match_token@33986, normalize_output_dir@24112, normalize_separation_backend@32885, normalize_variant_label@32854, now_ms@34900, parse_flat_playlist_items@26727, phase2_hf_archive_sink@10628, phase2_pip_output_sink@10596, prepare_tts_text@34141, read_exact_saved_cookie_file@4787, redact_auth_credential_locators@23760, remove_job_cookie_secret@30117, remove_job_log_files_detailed@23011, remove_path_recursively@23136, replace_global_instagram_auth_cookie_with@30632, resolve_download_preset@27878, resolve_experimental_backend_batch_targets@33671, resolve_global_instagram_browser_source@30539, resolve_tiktok_embed_video_target@14440, run_phase2_logged_install@10574, surreal_cookie_path_redirected@4573, surreal_installed_destination@29454, surreal_installed_download_folder@29651, surreal_installed_profile@4489, surreal_subscription_cookie@4587, surreal_youtube_auth_fingerprint@4470, surreal_youtube_saved_auth@4521, surreal_youtube_saved_session@4481, trial_provider_failure@14254, tts_backend_dir_name@32945, tts_backend_priority@32994, tts_variant_dir@32898, validate_surreal_desktop_youtube_params@29528, verify_isolated_voice_venv@jobs_dub_render.rs:206, verify_localization_preview_artifact_for_consumer@31985, voice_qc_messages@34772, write_job_cookie_secret@30108, write_localization_export_archive@15039, youtube_auth_material_key_from_cookie@4464, youtube_lane_start_interval_secs@22613, youtube_refresh_subscription_id@1928, youtube_selected_auth_fingerprint@22763.
Children: job_group_key@jobs_search_groups.rs:42, check_source_index_output@playlist_index.rs:325, flat_metadata_args@:233, clean_dub_requested@jobs_dub_media.rs:10, dub_variant_key@:6, render_isolated_mix@:33, render_isolated_mux@:195, isolated_voice_env@jobs_dub_render.rs:177, owned_directory@:250, owned_file@:226, owned_voice_output@:157, render_isolated_voice@:25, runtime_directory@:235, runtime_file@:231.

**Items that reach SQLite (mixed; all are provider-execution entry points the SurrealDB workers call):**

| Item | Reaches SQLite through |
|---|---|
| download_yt_dlp_url_to_library@29737, trial_ytdlp_video_download@29665, trial_youtube_download@29474, surreal_desktop_youtube_download@29487, trial_tiktok_download@surreal_tiktok.rs:34 | `resolve_downloads_dir_for_job`@27493 → `download_destination::resolve`@89; also `ingest_ytdlp_download_metadata`@29948 |
| run_command_output_with_control_inner@25488, run_trial_provider_command@25472, transfer_trial_video@28167, transfer_trial_provider_asset@28203, transfer_trial_direct_video@28177, trial_instagram_single_sources@surreal_instagram.rs:31, trial_instagram_download@:50, trial_instagram_refresh_capabilities@:64 | `read_command_pipe_with_progress`@25388 → `set_progress`@21340 and `ingest_ytdlp_download_metadata`@26967; direct `is_canceled`@25547 |
| run_yt_dlp@26113, run_trial_yt_dlp@26123, trial_youtube_refresh@26602, trial_legacy_youtube_refresh@26618, surreal_youtube_auth_preflight@4126, trial_tiktok_refresh@surreal_tiktok.rs:92 | tools YouTube PO provider path → `lock_provider_lifecycle`@tools.rs:5724 → `external_command_cancel_requested`@140 → `is_canceled`@21771 |
| type AttemptDirectoryGuard@28831 | `Drop`@28934 calls `is_canceled` |
| type SubscriptionIndexReceipt@playlist_index.rs:15 | `begin`@86 → `subscription_publication::begin_index`@14; `fail`@161 → `is_canceled` |

### 2.2 library (`library.rs`; `library_query.rs` is its child)

**Clean types:** CanonicalMediaSource@29, DownloadPreflightRow@36, MediaPathObservation@66 (6 files), DownloadLineageBackfillState@2816, FallbackResyncReport@3905, LibraryFileDeleteReceipt@2320, LibraryFileDeleteResult@2266, LibraryItem@2742 (12 files), LibraryPage@2836, LibraryRemovalPage@2285, PhysicalOutputGuard@4439, YoutubeSingleHistoryPage@2824; HydratedLibraryItem@library_query.rs:129, LibraryGroupingItem@:187, LibraryCollectionSnapshot@:197; `LibraryQueryOptions` and `LibrarySelectionSnapshot` from the `library-query` crate.

**Clean functions:** canonical_media_source@604 (16 files), classify_direct_download_execution@3512, invalidate_media_path_observation_rewrite_memory@484, path_is_under_root@2955, prepare_isolated_local_media_item@4798, prepare_media_item@4788, probe_media_path_read_only@372 (4 files), replace_root_prefix@2961, request_thumbnail_cache_maintenance@5068, resolve_media_path@97, sha256_of_file@3916, source_membership_kind@911, thumbnail_cache_path@2997, thumbnail_timestamp_seconds@3003, thumbnail_cache_status (desktop only).

No used item touches SQLite. SQLite code interleaved in the probe region: observe_media_path@201, observe_media_path_with_conn@209, observe_media_path_for_preflight@259, observe_media_path_fresh@307, observe_media_path_fresh_with_causal@311, persist_media_path_observation_invalidation@461, persist_…_rewrite_invalidation@472, invalidate_media_path_observation@491, invalidate_media_path_observation_rewrite@500, commit_media_path_observation_if_current@522, queue_media_path_reconcile@561.

### 2.3 root_rebind (`root_rebind.rs`)

**Clean types and consts:** ROOT_ALIAS_SCHEMA_VERSION@21, ROOT_REBIND_RECEIPT_SCHEMA_VERSION@22, MAX_IDENTITY_EVIDENCE@23, ALIAS_TARGET_CACHE_TTL@39 (test-only use), ROOT_REBIND_OPERATION_LOCK@43, RootAliasRecord@90, RootAliasesConfig@100, RootIdentityEvidence@116, RootRebindRowChange@127, RootRebindDryRun@136, RootRebindReceipt@172, RootRebindTaskStatus@190.

**Clean functions:** submit_root_rebind_task@315, submit_root_rebind_task_cancellable@323, canonical_root_components@632, descendant_remainder@653, join_root@666, load_root_aliases@676, resolve_alias_path@785, historical_alias_candidates@803, resolve_active_alias_path@819 (6 files), map_queued_destination_fields@917, running_job_affects_rebind@990, record_affected_running_job@1029, refuse_if_running_jobs_affected@1049, feature_root_matches@1097, verify_identity_evidence@1108, canonical_identity_old_root@1249, select_identity_evidence_candidates@1271, trusted_identity_evidence_from_selection@1382, root_rebind_receipt_status@1495, validated_receipt_path@1507, list_root_rebind_receipts@1523, finish_verified_backup@1584, verify_feature_and_alias_backups@1709, path_rebind_change@1784, queued_destination_change@1830, reject_unrecorded_changes@1905, feature_root_rebind_change@1967, validate_proposed_root_alias@2054, probe_rebind_roots@2069, apply_recorded_feature_change@2179, reject_unrecorded_feature_match@2199, reject_unrecorded_feature_match_config@2204, verify_recorded_feature_state@2285, activate_receipt_alias@2426, remove_receipt_alias@2455, receipt_alias_is_exact@2564.

**SQLite functions in the same file (none used by SurrealDB; 23 functions, about 695 lines):** table_exists@890, count_path_column@901, count_queued_destination_matches@941, affected_running_destination_job_ids@960, refuse_affected_running_jobs@1039, root_rebind_dry_run@1059, canonical_identity_evidence_paths@1224, derive_trusted_identity_evidence@1363, create_verified_backup@1549, verify_prepared_backups@1678, collect_path_changes@1754, collect_queued_destination_changes@1804, collect_database_rebind_changes@1849, reject_unrecorded_database_matches@1893, collect_rebind_changes@1948, prepare_root_rebind@1987, prepare_root_rebind_cancellable@1997, apply_recorded_database_changes@2117, verify_recorded_database_state@2241, apply_prepared_root_rebind@2308, apply_prepared_root_rebind_cancellable@2317, rollback_root_rebind@2470, reconcile_incomplete_root_rebinds@2591, plus const MAX_REBIND_IN_FLIGHT_JOB_IDS@958.

### 2.4 video_libraries, db, subscriptions

**video_libraries**
- Clean: VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION@10, VideoLibraryRow@13, VideoLibraryUpsert@26, VideoLibraryBundleFile@35, VideoLibraryBundleSummary@46, VideoLibraryMetadataTransferRequest@54, VideoLibraryMetadataTransferSummary@65, default_video_library_root@409, normalize_library_name@487, normalize_library_root@497.
- SQLite: ensure_default_video_library@92, used only by the test in `surreal_desktop_bootstrap.rs:372`.

**db / database_runtime**
- Clean: JOB_ATTEMPT_HISTORY_LIMIT@db.rs:29; DTOs in `database_runtime.rs`: DatabaseRuntimeSnapshot@225, WalHealth@245, WalCheckpointReceipt@261, CheckpointMaintenanceHealth@278.
- Their field types also have to move: ConnectionReuseProof@629, ActiveDatabaseOperation@180, DatabaseOperationReceipt@202, DatabaseMode@81, DatabasePriority@89.
- SQLite: `AppDatabase::retired`@2453 (`surreal_desktop_mode.rs:2149`), `ensure_schema`@db.rs:3601 (bootstrap test only).

**subscriptions**
- Clean types and consts (40): EXPORT_SCHEMA_VERSION@15, MIN_SUPPORTED_EXPORT_SCHEMA_VERSION@16, YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR@21, …_ASSISTANT@22, DEFAULT_REFRESH_INTERVAL_MINUTES@26, FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME@29, FOURKVDP_SUBSCRIPTION_ENTRIES_CSV_FILENAME@30, YT_DLP_ARCHIVE_FILENAME@31, DEFAULT_LEGACY_IMPORT_MAX_DEPTH@91, …_MAX_FILES@92, MAX_LEGACY_ANALYSIS_MAX_DEPTH@93, …_MAX_FILES@94, LEGACY_4KVDP_GROUP_ALL@100, …_SUBSCRIPTIONS@101, …_PLAYLISTS@102, YoutubeSubscriptionRow@105, YoutubeSubscriptionSubscribeDisposition@158, YoutubeSubscriptionSubscribeResult@164, YoutubeSubscriptionUpsert@170, YoutubeSubscriptionStatusChangeReceipt@193, YoutubeSubscriptionOutputPreviewRequest@199, YoutubeSubscriptionOutputPreview@209, YoutubeSubscriptionGroupRow@216, YoutubeSubscriptionGroupUpsert@224, YoutubeSubscriptionArchiveSeedSummary@230, ExistingDownloadsImportSummary@239, YoutubeSubscriptionsExportSummary@295, YoutubeSubscriptionsImportSummary@301, YoutubeSubscriptionsImport4kvdpSummary@308, YoutubeSubscriptionsImport4kvdpStateSummary@321, YoutubeImportedIdentityEnrichmentSummary@347, YoutubeSubscriptionsExportFile@364, YoutubeSubscriptionsExportEntry@372, SubscriptionsExportReceipt@1843, FourkvdSubscription@2184, FourkvdSubscriptionEntryRow@2209, Legacy4kvdpContainerKind@2227, FourkvdDownloadEvidence@2249, YoutubeSubscriptionVideos@4602, SubscriptionActivityRow@5134, SubscriptionDownloadActivityRow@5286.
- Clean functions: compute_next_check_at_ms@935, normalize_legacy_scan_limit@1757, read_subscriptions_export_state@1873, write_subscriptions_export_state@1880, prune_subscriptions_export_dir@1909, normalize_imported_source_status@2171, resolve_legacy_4kvdp_state_db_path@2858, youtube_source_membership_kind@3358, normalize_import_match_path@3383, classify_legacy_4kvdp_kind@3518, resolve_legacy_output_dir@3539, read_archive_file_ids@4487, parse_pending_subscription_video_rows@4704, extract_youtube_id_from_filename@4759, compute_youtube_subscriptions_archive_stats@5097, fourkvd_title@5536, fourkvd_basename@5556, fourkvd_normalize_dirname@5570, youtube_video_id_from_url@5584, infer_youtube_ids_from_dir@5853, collect_media_files@5905, normalize_copied_upsert@6093, normalize_youtube_url@6210, youtube_subscription_source_identity@6263, copied_youtube_refresh_url@6347, sanitize_folder_map@6390, default_folder_map@6409, normalize_output_dir@6429.
- SQLite, third-party reader only (to isolate, not delete): open_legacy_4kvdp_state_db@2867, read_4kvdp_download_evidence@3207, has_4kvdp_download_evidence_schema@3255, read_legacy_4kvdp_state_rows@3482.

### 2.5 Remaining modules (every used item is clean unless stated)

- **subtitle_tracks:** SubtitleTrackRow@16 (13 files), load_document_from_path@112, prepare_version_document@134, lock_version_publication@151, versionless_stem@262.
- **speakers:** ItemSpeakerSetting@9, normalize_optional_string@247, normalize_profile_paths@258, encode_profile_paths@283, decode_profile_paths@291.
- **voice_plans:** ItemVoicePlan@8, ItemVoicePlanUpsert@21, ReusableVoicePlanDefault@31, reusable_voice_plan_default_from_parts@206, promote_benchmark_candidate_to_reusable_voice_plan_default@241, normalize_goal@316, normalize_optional_string@326, combine_note_parts@337.
- **job_target_migration:** download_target_key@21, the only item used (5 files).
- **diagnostics:**
  - Clean: DiagnosticsBundleResult@49, DiagnosticsBundleManifest@61, BundleAppInfo@76, BundleEngineInfo@82, BundleOsInfo@87, BundleDbInfo@118, BundleJobsInfo@124, BundleJobRow@130, emit_trace_event@26, engine_version@151, export_models_inventory@418, job_status_as_str@493, export_config_summary@503, log_path_candidates@581, write_pretty_json_to_zip@598, write_redacted_jsonl_file_to_zip@611, redact_free_text@727, directory_size_bytes_best_effort@797, zip_err_to_io@840.
  - Mixed: storage_breakdown@155, with the retired branch at `:164`.
- **tools:**
  - Clean types: YtDlpToolsStatus@304, InstagramProfileProviderStatus@690, TtsNeuralLocalV1PackStatus@10220, TtsVoicePreservingLocalV1PackStatus@12924.
  - Clean functions: ytdlp_tools_status@337, ytdlp_tools_status_forced@342, stage_instagram_profile_enumerator@711, instagram_profile_provider_status@739, ensure_instagram_profile_provider@877, youtube_po_provider_verification_progress@1093, provider_file_identity_diagnostics@2720, shutdown_youtube_po_provider@6575, python_toolchain_status@7875, phase2_packs_install_plan@7926, phase2_pack_step_satisfied@7979, pack_integrity_manifest_status@8003, install_portable_python@8698, install_python_toolchain@8793, python_venv_python_path@8846, install_spleeter_pack@9120 and `_if_needed`@9753, install_diarization_pack@10072 and `_if_needed`@10153, tts_preview_pack_status@10161, install_tts_preview_pack@10178 and `_if_needed`@10331, install_voice_clone_cosyvoice_v1_pack@12437 and `_if_needed`@12739, tts_neural_local_v1_pack_status@12749, install_tts_neural_local_v1_pack@12838 and `_if_needed`@12941, tts_voice_preserving_local_v1_pack_status@12951, install_tts_voice_preserving_local_v1_pack@13079 and `_if_needed`@13194.
  - Desktop only (line numbers not captured): demucs_pack_status, diarization_pack_status, ffmpeg_tools_status, js_runtime_tools_status, performance_tier_status, portable_python_status, spleeter_pack_status.
  - Mixed: probe_trial_youtube_po_provider@6330 → begin_provider_verification_progress@1103 → load_provider_installed_identity@4271.
- **youtube_protection:** PROVIDER_YOUTUBE@11, OPERATION_DOWNLOAD@12, OPERATION_ENUMERATION@13, ANONYMOUS_AUTH_FINGERPRINT@14, POLICY_STATE_OPERATION@20, COOLDOWN_META_KEY@25, YoutubeCooldownSettings@43, DownloaderOutcomeClass@88, DownloaderPolicyMode@120, DownloaderBaselinePolicy@153, DownloaderPolicySnapshot@184, DownloaderOutcomeSummary@207, DownloaderTransitionSummary@220, DownloaderTransitionEvidenceSnapshot@231, DownloaderPolicyHistory@241, DownloaderOutcomeClassTotal@252, DownloaderPolicyReplayReceipt@258, DownloaderHistoryCursor@272, DownloaderHistoryResetReceipt@319, DownloaderRuntimeCapabilities@348, runtime_capabilities@615, runtime_epoch_for_paths@642, runtime_identity_for_paths@646, classify_youtube_outcome@674, effective_policy@840.
- **provider_metadata:** DisplayTitleProvenance@78, ProviderTitleRepairClass@95, ProviderTitleRepairPageReceipt@124, ProviderTitleRepairStatus@139, RepairCandidate@154, valid_candidate_title@169, classify_repair_title@176, resolve_display_title_values@1096.
- **media_cleanup:** 12 DTOs (MediaCleanupRun@48 … CleanupIdentityRelinkJournal@200) and 18 clean helpers: stable_cleanup_candidate_id@1051, media_filename_key@1061, youtube_id_from_media_filename@1070, path_identity_keys@1096, path_within_roots@1109, native_file_identity@1197/1212/1219, parse_cleanup_relink_journal@2473, move_verified@2487, verify_path@2512, files_have_identical_bytes@2690, stable_variant_id@2841, staged_hashes_with_snapshot_cache@2953, paths_overlap@3193, normalize_path_key@3205, paths_equivalent_with_aliases@3228, is_media_file@3236, modified_ms@3261.
- **voice_library:** 5 DTOs@12-64, copy_profile_references@887, normalize_profile_kind@931, `_opt`@942, normalize_non_empty@949, normalize_token@960, encode_profile_paths@970, decode_profile_paths@978.
- **voice_cast_packs:** 4 DTOs@10-43, unique_role_key@576.
- **voice_templates:** 6 DTOs@12-66, copy_template_references@903, copy_single_template_reference@921.
- **voice_reference_candidates:** 5 types, load_reference_candidates@141, generate_isolated_reference_bundle@292, candidate_speaker_directory_name@524, unique_paths@575, normalize_apply_mode@590.
- **voice_reference_curation:** 3 types and 11 helpers@177-620.
- **voice_benchmarks:** 3 types, load_voice_benchmark_report@216.
- **image_subscriptions:** ImageSubscriptionSourceKind@9, ImageSubscriptionRow@25, ImageSubscriptionUpsert@53, validate_image_subscription@109.
- **instagram_subscriptions:** Row@15, Upsert@52, instagram_subscription_output_dir@357, normalize_copied_upsert@473, sanitize_folder_map@584.
- **tiktok_subscriptions:** Row@16, Upsert@49, normalize_upsert@285.
- **playlist_exclusions:** PlaylistExclusionReceipt@34, PlaylistExclusionPage@52.
- **localization_workspace_query:** WorkspacePage@5.
- **subscription_thumbnails:** MAX_PROJECTION_IDS@8, ThumbnailStatus@14, normalized_ids@31, read_cached (desktop).

## 3. Target layout

### 3.1 Rule: quarantine the SQLite side into a child module

For each SQLite-bearing module `M`, move the SQLite functions and SQLite tests into `M_sqlite.rs`, declared inside `M.rs` as:

```rust
#[path = "M_sqlite.rs"] mod sqlite;
pub use sqlite::*;      // or pub(crate) use, matching today's visibility
```

The child starts with `use super::*;`, which is the pattern `download_destination.rs`, `subscription_publication.rs` and `playlist_index.rs` already use.

Why this rather than moving the clean side to siblings:
- **Kept code never moves.** All 700+ imported items keep their file, line context and path, so `crate::jobs::JobRow` and the rest compile untouched in 81 surreal files.
- **Privacy works in the right direction.** A child sees every private item and private `use` of its parent, so moved SQLite code compiles as-is. The reverse move would need a `pub(crate)` edit on every private helper the SQLite code still uses.
- **A mistake in the move only affects code that will be deleted.**
- **MT-05 becomes file deletion** plus the short seam list in section 4.

The one mechanical edit per moved function: give it at least `pub(super)` so the parent's glob import still sees it. Parent tests and other modules then keep compiling unchanged.

You asked for sibling modules that the old module re-exports from. I recommend that only where the old module dies completely or where the NAS invariant asks for a dedicated home (3.2 to 3.4). For `jobs.rs` the sibling approach would move 10.6k lines of kept code and widen visibility on a large number of helpers; the quarantine moves 20k lines that are then deleted. Say if you want the sibling layout throughout and I will re-cut the steps.

### 3.2 Sibling extractions (old module re-exports)

| New file | Items moved | Old module keeps |
|---|---|---|
| `engine/src/media_probe.rs` | NAS probe pool, see 3.3 | `library.rs`: `pub(crate) use crate::media_probe::*;` plus `pub use crate::media_probe::MediaProbeCausalEnvelope;` |
| `engine/src/path_identity.rs` | `path_key`, `path_is_under_root`, `replace_root_prefix` from `library.rs:2944-2980`; `normalize_library_root` from `video_libraries.rs:497-514` | `library.rs`: `pub(crate) use crate::path_identity::{path_is_under_root, replace_root_prefix};` and a private `use …::path_key;`. `video_libraries.rs`: `pub(crate) use crate::path_identity::normalize_library_root;` |
| `engine/src/database_status.rs` | DatabaseMode, DatabasePriority, ActiveDatabaseOperation, DatabaseOperationReceipt, DatabaseRuntimeSnapshot, WalHealth, WalCheckpointReceipt, CheckpointMaintenanceHealth, ConnectionReuseProof | `database_runtime.rs`: `pub use crate::database_status::*;` so `db::…` paths survive until `db.rs` is deleted. Field names and serde attributes must be byte-identical because the frontend reads this shape. |
| `jobs.rs` (existing) | `JOB_ATTEMPT_HISTORY_LIMIT` (value 5) | `db.rs:29` becomes `pub use crate::jobs::JOB_ATTEMPT_HISTORY_LIMIT;` |
| `engine/src/fourkvdp_reader.rs` | the four 4KVDP reader functions plus the inline query at `fourkvdp_import.rs:437-442`, behind signatures with no `rusqlite` type | `subscriptions.rs`: `pub(crate) use crate::fourkvdp_reader::*;` |

Clean items that live in files which die completely, and must be re-homed before MT-05:
- `download_target_key` (`job_target_migration.rs:21`) → `jobs.rs`.
- `JobSearchPage` (`jobs_search.rs:7`) → `jobs_search_groups.rs`.
- `HydratedLibraryItem`, `LibraryGroupingItem`, `LibraryCollectionSnapshot` (`library_query.rs`) → `library.rs`.
- `WorkspacePage` → stays; quarantine the two query functions.
- `PlaylistExclusionReceipt`/`Page` → stay; quarantine the rest.

### 3.3 NAS probe pool: exact move to `media_probe.rs`

Move verbatim from `library.rs` (cut and paste, never copy, so each `static` exists once):
- Types: `MediaPathObservation` (66-71), `MediaProbeCausalEnvelope` (74-78).
- Consts: `MEDIA_PATH_OBSERVATION_TTL` (80, 30 s), `MEDIA_PATH_OBSERVATION_TIMEOUT` (81, 1,500 ms), `MEDIA_PATH_PROBE_QUEUE_CAPACITY` (83, 64), `MEDIA_PATH_PROBE_WORKERS` (84, 4), `MEDIA_PATH_OBSERVATION_CACHE_CAPACITY` (85, 4,096).
- Statics: `MEDIA_PATH_OBSERVATIONS` (86-87), `MEDIA_PATH_OBSERVATION_GENERATIONS` (88-89), `MEDIA_PATH_PROBE_POOL` (100-102).
- The `#[cfg(test)] thread_local! MEDIA_PATH_FRESH_PROBE_DISPATCH_COUNT` (about 194-197).
- Functions: `media_path_probe_pool` (104-132), `media_path_observations` (134), `media_path_observation_generations` (138), `media_path_observation_generation` (142), `bound_media_path_observation_generations` (153), `cache_media_path_observation` (170), `probe_media_path_read_only` (372-383), `media_path_observation_from_probe_receive` (385), `emit_media_path_probe_completed` (395), `media_path_probe_details` (424), `invalidate_media_path_observation_memory` (442), `invalidate_media_path_observation_rewrite_memory` (484), `media_path_observation_from_str` (513).

Stay in `library.rs` (SQLite, later quarantined): `MEDIA_PATH_RECONCILE_QUEUE_CAPACITY` (82), `MEDIA_PATH_RECONCILER` (90-92), `MEDIA_PATH_RECONCILE_PENDING` (93), and the eleven SQLite functions listed in 2.2. `resolve_media_path` (97-99) is clean and stays.

Visibility: every moved private item becomes `pub(crate)`, because the SQLite functions left behind and the `library.rs` tests still call them. No other edit.

Zero-behaviour-change conditions:
- The thread name `voxvulgi-media-probe-{index}` and the five constant values are unchanged.
- The moved closure depends only on `std`, `AppPaths`, `serde_json` and `crate::diagnostics::emit_trace_event` (clean, `diagnostics.rs:26`).

Tests that move with it (pure, no SQLite), all top-level `#[cfg(test)]` functions in `library.rs`:
- `media_observation_cache_is_bounded_and_evicts_oldest_entry` (7890)
- `media_observation_generation_map_is_bounded_beyond_4096_paths` (7913)
- `nas_probe_receipt_preserves_causal_envelope_generation_source_duration_and_result` (7932)
- helper `media_path_fresh_probe_dispatch_count` (7770)

Tests that stay with SQLite and die in MT-05:
- `fresh_probe_is_never_cached_and_observes_a_deletion_immediately` (7776)
- `media_observation_invalidation_failure_is_truthful_and_keeps_memory_generation` (7815)
- `bounded_probe_timeout_persists_as_slow_not_unreachable` (7855)
- `invalidation_generation_rejects_late_probe_commit` (7955)
- four alias/dedupe tests (8007-8358)

Before they die, add three pure tests to `media_probe.rs`:
- a pin of the five constants;
- Timeout → `Slow` and Disconnected → `Unreachable` (the pure half of 7855-7861);
- `probe_media_path_read_only` returns `Present` for an existing temp file and `Missing` for an absent one.

### 3.4 Path helpers and root rebind

**`path_identity.rs`.** Move the four functions verbatim. There are three different normalisers in the tree and they must not be merged:
- `library::path_key` (lower-cases, strips `//?/`);
- `media_cleanup::normalize_path_key` (`:3205`);
- `root_rebind::root_components` (`:595`).

No pure unit test exists today for `path_key`, `path_is_under_root`, `replace_root_prefix` or `normalize_library_root`. The only coverage is the SQLite test at `library.rs:7618` and the four SQLite tests in `video_libraries.rs`. So step N0 adds golden-vector tests in place first, and the same tests move with the code.

**`root_rebind.rs`: nothing NAS-related moves.** Quarantine the 23 SQLite functions from 2.3, the const at 958, line 5 (`use rusqlite::…`) and line 2 (`use crate::db`) into `root_rebind_sqlite.rs`. Alias load/resolve/validate, receipts, the bounded task executor (`submit_root_rebind_task`@315), `finish_verified_backup`@1584 and the timeouts (`ALIAS_TARGET_PROBE_TIMEOUT` 300 ms@30, `ALIAS_WRITE_TARGET_PROBE_TIMEOUT` 3 s@34) stay where they are.

Of the 31 tests in `mod tests` (2610-4064):
- 16 use SQLite and move to the child: 2673, 2753, 2957, 3003, 3100, 3192, 3220, 3244, 3305, 3393, 3472, 3523, 3564, 3609, 3652, 3864, plus the fixture at 2635.
- 15 stay: 2693, 2778, 2799, 2831, 2866, 2924, 2942, 3710, 3742, 3773, 3786, 3812, 3904, 3967, 4035.

**`video_libraries.rs`.** After `normalize_library_root` moves, quarantine the 15 SQLite functions (about 384 lines) and all 4 tests. The 700 ms root-existence bound at `:473` is inside SQLite code and will be deleted; the SurrealDB side already has its own copies at `surreal_desktop_downloads.rs:213` and `surreal_desktop_subscriptions.rs:419`.

## 4. Seams: kept code that calls SQLite

These are the only places where code reachable from SurrealDB calls a function that touches SQLite directly. Today each one fails softly because `db::open_readonly` / `write_context` return a retired error (`database_runtime.rs:2474`). The "retired outcome" is what must be inlined when the SQLite arm is deleted. Each outcome must be confirmed against the caller; the two that matter most are flagged.

| # | SQLite callee | Callers in kept code | Retired outcome to keep |
|---|---|---|---|
| S1 | `jobs::is_canceled`@21771 | `external_command_cancel_requested`@140 (no-probe arm), `run_command_output_with_control_inner`@25547, `:27445`, `:27976` (propagates with `?`, must be confirmed unreachable for SurrealDB), `:28127` (`Self::Job` arm), `AttemptDirectoryGuard::drop`@28938, `SubscriptionIndexReceipt::fail`@playlist_index.rs:161 | shutdown flag only; the SurrealDB worker's `enter_with_cancel_probe` supplies cancellation |
| S2 | `jobs::set_progress`@21340 | `read_command_pipe_with_progress`@25438 (`let _ =`) | no-op |
| S3 | `jobs::source_subscription_id_for_job`@26949 and `provider_metadata::upsert_provider_metadata`@780 | `ingest_ytdlp_download_metadata`@26967, called at `:25415` (`let _ =`) and `:29948` (propagates with `?`, must be confirmed not reached with a native destination) | `None`; upsert skipped |
| S4 | `download_destination::resolve`@89 | `resolve_downloads_dir_for_job`@27493, used at `:29778` | delete the job arm; `resolve_native`@76 is the SurrealDB path |
| S5 | `subscription_publication::begin_index`@14 | `SubscriptionIndexReceipt::begin`@playlist_index.rs:86 | UNVERIFIED which SurrealDB path constructs the receipt |
| S6 | tools provider-identity lineage: `require_exact_committed_provider_identity_lineage`@1537, `commit_adopted_provider_identity`@1808, `load_provider_installed_identity`@4271, `load_provider_install_lineage`@4408, `delete_provider_install_lineage`@4464, `release_provider_install_owner`@4473 | `begin`/`finish_provider_verification_progress`@1103/1192, `reconcile_provider_lineage_before_verification`@2011, `authenticate_*`@1573/1596, `reconcile_interrupted_provider_install_with_checks`@4925, `adopt_embedded_complete_provider_payload_with_progress`@1799 | identity `None`. This is the largest real rewrite. Whether provider-install lineage needs a SurrealDB home or a file-based one is a design decision, not a mechanical one. |
| S7 | `diagnostics::storage_breakdown`@155 | SurrealDB diagnostics (`surreal_parity_diagnostics.rs:367`, `surreal_desktop_mode.rs:1687`), shared command `diagnostics_storage_breakdown` | keep the `surrealkv`/`sqlite_backup`/`worker_media` arm |
| S8 | `lib.rs` `phase2_canonical_install`@4143 | `phase2_install_latest_state_with`@13803 | keep the retired arm (4146-4153) |
| S9 | 4KVDP reader (four functions) | `fourkvdp_import.rs:360`, `identity_enrich.rs:303/313`, `analyze_legacy_archive_root`@1375 (shared command `legacy_archive_analyze`) | isolate, not delete |

Reached only through SQLite-flavour entry points (the non-SurrealDB arm of `handle_agent_request`, `localization_offline_proof::run_offline_localization_proof*`, and voice apply helpers), so expected to disappear without a rewrite:
`jobs::{list_jobs, enqueue_import_local, start_runner, set_runtime_max_concurrency, get_job_tracks_runtime_snapshot, enqueue_with_type_item_batch_track_and_id}`, `library::{list_items_by_file_status, get_item_by_id, get_item_by_canonical_media_path, add_item_to_localization_workspace}`, `speakers::{list_item_speaker_settings, upsert_item_speaker_setting}`, `subtitle_tracks::{list_tracks, get_track}`, `voice_plans::{get_item_voice_plan, upsert_item_voice_plan}`, `voice_cast_packs::get_voice_cast_pack`, `voice_templates::get_voice_template`, `subscriptions::{set_youtube_subscription_manual_status, youtube_subscriptions_activity}`.

`localization_offline_proof.rs` has no `rusqlite` import but 8 of its 21 functions drive the SQLite runner. The SurrealDB bridge uses only `OfflineLocalizationProofRequest` and the status record.

## 5. Ordered steps

### Commands (UNVERIFIED forms; the crates appear not to share a workspace)

- **E-check:** `cd product/engine && cargo check --all-targets`
- **E-test `<filter>`:** `cd product/engine && cargo test --lib <filter>`
- **D-check:** `cd product/desktop/src-tauri && cargo check --all-targets`, and the same with `--features surreal_desktop_build`
- **Path gate:** `python governance/scripts/wp0354_path_identity.py` against a profile copy, compared with the MT-02 baseline (interface UNVERIFIED)

Every engine step ends with E-check and D-check in both flavours unless stated.

### Phase 0, serial

| Step | Work | Files | Check | Effort |
|---|---|---|---|---|
| P0 | Operator checkpoint commit of the uncommitted SurrealDB work (refinement open decision 4) | none | none | 0 |
| P1 | Scaffolding so later agents never edit `lib.rs`: declare `media_probe`, `path_identity`, `database_status`, `fourkvdp_reader` (empty files). Move `JOB_ATTEMPT_HISTORY_LIMIT` to `jobs.rs`, re-export from `db.rs:29`. | `lib.rs`, 4 new files, `jobs.rs`, `db.rs` | E-check, D-check | 7 files, 1 item |

### Phase 1, NAS, serial

| Step | Work | Files | Check | Effort |
|---|---|---|---|---|
| N0 | Characterisation tests in place. Golden vectors for `path_key`/`path_is_under_root`/`replace_root_prefix`: `\\MIR\share\a`, `\\mir\share\a`, `//?/UNC/MIR/share/a`, `\\?\Z:\a`, `Z:\a\`, trailing slash, mixed case, non-prefix path. `normalize_library_root`: empty, NUL, relative, existing tempdir, missing absolute. Constant pin for the probe pool. Record the path-gate baseline. | `library.rs` tests, `video_libraries.rs` tests | E-test `path_key`, `normalize_library_root`, `media_observation` | 2 files, about 6 tests |
| N1 | Extract `media_probe.rs` per 3.3 | `library.rs`, `media_probe.rs` | E-test `media_probe`, `media_observation`, `nas_probe`, `fresh_probe`, `bounded_probe`, `invalidation_generation` | 2 files; 2 types, 5 consts, 3 statics, 13 functions, 3 tests moved, 3 added |
| N2 | Extract `path_identity.rs` per 3.4 | `library.rs`, `video_libraries.rs`, `path_identity.rs` | E-test `path_identity`, `relocate_and_root_transfer`, `video_libraries`; path gate | 3 files; 4 functions and the N0 tests |
| N3 | Quarantine `root_rebind_sqlite.rs` | `root_rebind.rs`, new child | E-test `root_rebind` (31 tests, same pass count) | 2 files; 23 functions, 16 tests |

### Phase 2, parallel after N3

Each group owns disjoint files. None edits `lib.rs`.

| Group | Work | Files owned | Check | Effort |
|---|---|---|---|---|
| A | DTO move to `database_status.rs` | `database_runtime.rs`, `database_status.rs` | E-test `database_runtime`; D-check | 2 files, 9 types |
| B | `library-query`: split into `types.rs` (three serde types and `from_priority`) and SQLite code behind a new `sqlite` feature. Engine enables `features = ["sqlite"]`. | `library-query/**`, one line in `engine/Cargo.toml` | `cargo test` in `library-query`; E-check | about 5 files |
| C | Replace the two `rusqlite` error constructions in `surreal_parity_media_cleanup.rs` with literal text, plus a temporary test pinning each literal to the current `EngineError::Database(...)` string | `surreal_parity_media_cleanup.rs` | E-test `media_cleanup_no_rows` | 1 file, 2 sites |
| D | 4KVDP: move the four reader functions and the query from `fourkvdp_import.rs:437-442` into `fourkvdp_reader.rs` with plain-row signatures, so `fourkvdp_import.rs` and `identity_enrich.rs` name no `rusqlite` type. Must finish before group S. | `fourkvdp_reader.rs`, `subscriptions.rs` (4 functions only), `fourkvdp_import.rs`, `identity_enrich.rs` | E-test `4kvdp`, `fourkvd` | 4 files, 5 functions |
| Q1 | Small-module quarantine, one module per commit: subtitle_tracks, speakers, voice_plans, voice_library, voice_cast_packs, voice_templates, voice_benchmarks, voice_reference_candidates, voice_reference_curation, image_subscriptions, instagram_subscriptions, tiktok_subscriptions, playlist_exclusions, subscription_thumbnails, localization_workspace_query, image_library, job_target_migration (re-home `download_target_key` first) | those files plus children | E-test `<module>` each | 17 modules; about 130 SQLite functions, about 60 tests |
| Q2 | youtube_protection (29 functions, 17 tests), provider_metadata (14, 14), media_cleanup (39, 16), diagnostics (4, 1) | those files | E-test each | 4 modules |
| Q3 | video_libraries quarantine | `video_libraries.rs` | E-test `video_libraries` | 15 functions, 4 tests |
| S | subscriptions quarantine (after D) | `subscriptions.rs`, `subscription_activity_read_tests.rs` | E-test `subscriptions` | 101 functions (77 direct), 60 tests |
| L | library quarantine; re-home the three `library_query.rs` types | `library.rs`, `library_query.rs`, `library_query_tests.rs`, `library_delete_tests.rs` | E-test `library` | 96 functions (76 direct), 94 tests |
| T | tools quarantine; mark the six S6 callers with explicit `sqlite::` paths | `tools.rs` | E-test `tools` | 40 functions (12 direct), 38 tests |
| J | jobs quarantine in sub-steps by region, one agent because it is one file. Children `refresh_requests.rs`, `subscription_publication.rs`, `jobs_search.rs`, `image_recurring.rs` are already whole-file SQLite and need no move. Write S1-S5 call sites with explicit `sqlite::` paths so `grep "sqlite::" jobs.rs` is the MT-05 worklist. | `jobs.rs`, `jobs_sqlite.rs`, jobs children | E-test `jobs` after each sub-step; pass count unchanged | 334 functions (141 direct, about 20.7k lines), 196 tests |
| X | Freeze the drift fixture: replace `db::ensure_schema` in `surreal_desktop_bootstrap.rs:371-372, 445-489` and the `rusqlite` backup in `native_profile.rs:301-326` with a checked-in snapshot of the empty v68 schema (table list, primary keys, seed rows), generated once while SQLite still builds | those two files plus one fixture | `cargo test --lib -- --include-ignored surreal_desktop_bootstrap surreal_desktop_runtime` | 2 files, 1 fixture |

MT-03 exit gate: path gate identical to the MT-02 baseline, and no `surreal_*` file outside the two frozen tests contains the string `rusqlite`.

### Phase 3, MT-04, desktop, serial (one agent; `lib.rs` is one file)

| Step | Work | Check |
|---|---|---|
| K1 | Make SurrealDB startup unconditional (section 6.1) | D-check; packaged headless start on a prepared profile copy (VV-STARTUP-004) |
| K2 | Delete the 274 SQLite-only command bodies and their private helpers (section 6.3) | D-check; `cargo test` in desktop |
| K3 | Shrink `AppState`; resolve the retired branches (section 6.2) | D-check; desktop tests |
| K4 | Remove the desktop `rusqlite` dependency (`Cargo.toml:39`) and the 16 SQLite-fixture tests (section 8) | D-check; `rusqlite` absent from the desktop dependency tree |

### Phase 4, MT-05, delete (after the open decision on profiles below schema v68)

| Step | Work | Check |
|---|---|---|
| Z1 | Inline the retired outcome at S1-S5, S7, S8; implement the S6 decision | E-check; `surreal_*` tests |
| Z2 | Delete SQLite-only tests, examples and bins (section 8) | E-check |
| Z3 | Delete quarantine children, consumers before providers so each deletion compiles. Suggested order (UNVERIFIED, the compiler decides): jobs children and `jobs_sqlite.rs` → subscription modules and voice modules → media_cleanup, playlist_exclusions, youtube_protection → subscriptions → video_libraries → library and `library_query.rs` → provider_metadata, speakers, subtitle_tracks, tools → root_rebind_sqlite, job_target_migration → `db.rs` and `database_runtime.rs`. | E-check after each; `cargo test --lib` |
| Z4 | `EngineError`, `library-query`, 4KVDP crate, remove `rusqlite` from `engine/Cargo.toml:18` (section 7) | `rusqlite` appears only under the 4KVDP reader crate in the dependency tree; path gate |
| Z5 | Prune helpers that are now dead (about 327 functions and 7.7k lines in `jobs.rs` by the scan). Private ones surface as `dead_code` warnings; `pub` ones do not, so this is best-effort and can be deferred. | E-check with no new warnings |

## 6. Desktop

### 6.1 Startup (`lib.rs:18864-20206`)

- Keep 18866-18879: the shutdown helper (make it unconditional on Windows) and the UI-preference helper.
- Replace 18880-18922 with the body of the `cfg!(feature = "surreal_desktop_build")` arm (18882-18896).
- Delete everything from 18923 to the end of `run`: the SQLite Tauri builder, the handler list at 19670, `AppState` construction at 19631-19636, `ensure_startup_database_ready` at 19106, and the checkpoint / connection-reuse / runner wiring at 20071-20195.
- Remove the `compile_error!` at 18860 and both features from `desktop/src-tauri/Cargo.toml:18-19`.
- In `surreal_desktop_mode.rs`, drop the `#[cfg(feature = "surreal_desktop_build")]` gates at 2070/2074 and the `#[cfg(not(...))]` arm at 2078.
- `handle_agent_request` (1681): keep only the `bridge_route` arm (1736-1737); the limit condition at 1713 becomes unconditional.
- `surreal_trial_mode.rs` and the `--surreal-trial` / `--surreal-rehearsal` flags: delete if no proof harness still uses `Startup::Rehearsal` (UNVERIFIED; operator decision).

### 6.2 `AppState` (`lib.rs:3299-3309`) and branches

- Remove `database`, `checkpoint_maintenance`, `connection_reuse`, `runner` and the `Drop` impl at 3312-3314. Update the constructor at `surreal_desktop_mode.rs:2146-2156`.
- Keep `paths`, `safe_mode_enabled`, `safe_mode_cli`, `startup`.
- `install_proof` is always `None` in SurrealDB mode. Remove it and the four SQLite functions in `install_proof.rs` (52-88) if no shared reader remains after K2; the compiler will show this.
- `lib.rs:4146` `phase2_canonical_install`: keep 4146-4153, delete 4144 and 4155-4168.
- `lib.rs:10231` `diagnostics_info`: keep the `surrealkv` path.
- `lib.rs:13759` `phase2_transfer_status_readback`: the function reduces to its early return. Callers are in `phase2_transfer_delay.rs` (47, 61, 76).
- `engine/src/diagnostics.rs:164`: keep the first arm.
- `agent_control.rs`: keep `catalog()` and input validation (used at `surreal_desktop_bridge.rs:110, 871`). Delete `recent_attempts`@170, `execute`@325-663 (`AppDatabase::for_paths`@484, `DatabaseOperationContext`@571) and `handle`@671.
- `surreal_desktop_commands_diagnostics.rs:16-60, 110-116`: no code change needed once group A has landed, but the `use voxvulgi_engine::db;` paths must switch to `database_status` before `db.rs` is deleted.

### 6.3 Command bodies

- **Shared, stay (117).** 114 are clean. Three need a change:
  - `diagnostics_info`@10225 (inline the SurrealDB arm);
  - `diagnostics_storage_breakdown`@12109 (seam S7);
  - `legacy_archive_analyze`@16140 (goes through the 4KVDP reader).
- **SQLite-only, delete (274).** These are the handler names not registered through `super::`:
  - 270 in `lib.rs` (about 5,077 lines; 243 flagged as touching SQLite);
  - 2 in `library_query_rows.rs` (keep the `LIBRARY_PROJECTION` semaphore, used at `surreal_desktop_mode.rs:192`);
  - 1 in desktop `subscription_thumbnails.rs`;
  - 1 in desktop `localization_workspace_query.rs`.
- **Scale in `lib.rs`.** 275 of 608 non-test functions touch SQLite (about 7.5k lines), but only 17 do so directly. The rest are command wrappers.
- **Named non-command helpers to delete:** `run_offline_update_preservation_seed_one_shot`@669, `run_offline_localization_proof_one_shot`@889, `trace_database_command_error`@5712, `ensure_startup_database_ready`@6250, `diagnostics_count_value`@9628, `diagnostics_key_counts`@9634, `build_job_queue_snapshot`@9659, `build_library_snapshot`@9709, `query_localization_home_jobs_by_item`@10651, `query_localization_home_tracks_by_item`@10729, `build_localization_home_outputs`@11036, `database_runtime_status`@12120, `database_checkpoint_passive`@12153, and the SQLite `agent_handle_*` routes (`agent_handle_subscriptions_activity`@2188, `agent_handle_jobs_tracks`/`jobs_tracks_bridge_response`@2248, `agent_handle_subscription_status`@2823).
- **Constraint.** About 182 `lib.rs` functions are reachable from the SurrealDB files, so K2 must delete by handler name and let the compiler confirm each helper is unused, not by line range.

## 7. `EngineError::Database` and `library-query`

### 7.1 `EngineError::Database` (`error.rs:21-22`)

- Do not change the variant before MT-05. About 33 SQLite sites construct or match it (library 11, jobs 10, provider_metadata 4, database_runtime 3, others 5). All of them are deleted in Z3, so changing the payload earlier would be churn in dead code.
- In MT-03 (group C) only the two SurrealDB sites change, to literals pinned by a temporary test:
  - `"database error: Query returned no rows"`
  - `format!("database error: Invalid column type Null at index: {index}, name: {name}")`
  - The exact rusqlite 0.40.2 wording is UNVERIFIED; the pin test settles it while rusqlite still builds.
- In Z4, change the variant to `#[error("database error: {0}")] Database(String)` with no `#[from]`. The 4KVDP reader maps its errors with `.to_string()`, so the 4KVDP failure text the UI shows today is unchanged.
- No desktop file names the variant. `DatabaseRuntime(String)` stays as it is.

### 7.2 `library-query`

- MT-03 (group B): put `rusqlite` behind a `sqlite` feature. Only `engine/src/library_query.rs` and `library_query_tests.rs` use the SQLite functions.
- Z4: move the three types into `engine/src/library.rs` (or a small `library_search_types.rs`) and update `hydration.rs:10`. Delete the crate with its `.sql` files and `tests.rs`.
- Keeping the crate as a types-only crate is also valid if anything else consumes it (UNVERIFIED; the desktop `Cargo.toml` does not reference it).

### 7.3 4KVDP reader

- The WP default is "isolate outside the engine crate". In Z4, lift `fourkvdp_reader.rs` into its own crate (for example `product/fourkvdp-reader`) with the only `rusqlite` dependency, opened read-only as today (`SQLITE_OPEN_READ_ONLY | NO_MUTEX`).
- The engine would then depend on that crate, so bundled SQLite stays linked into the app. If "no SQLite in the binary" is the goal, the alternative is a Python `sqlite3` helper like the migrator. That is an operator decision.

## 8. Tests

The test census is by the same scan: a test counts as SQLite if its body or a resolved callee references SQLite.

**SurrealDB code tested through SQLite fixtures (need a fixture replaced, step X):**
- `surreal_desktop_bootstrap.rs` `tables_and_seed_rows_match_an_empty_sqlite_database`@445 (uses `db::ensure_schema`@371, `ensure_default_video_library`@372, a `rusqlite` read at 448-489).
- `surreal_desktop_runtime/native_profile.rs` `native_profile_equals_a_migrated_empty_sqlite_profile`@301 (`rusqlite` backup at 310-314).

**SurrealDB tests flagged only because they cross a seam, no fixture (re-run after Z1):**
- 8 of 9 tests in `surreal_desktop_bridge.rs` (through `provider_probe::start` → S6).
- `jobs/surreal_instagram.rs:521` (S2/S3).
- `jobs/surreal_tiktok.rs:608` (S4).

**NAS coverage that exists only as SQLite tests and is lost unless the SurrealDB side has an equivalent (UNVERIFIED that it does):**
- `library.rs` 7776, 7815, 7855, 7955 (fresh probe, invalidation, timeout persistence, late commit).
- `library.rs` 8007-8358 (alias-aware dedupe, disconnected alias, historical mp4 matrix).
- `library.rs` 7618 (relocate invalidation).
- `root_rebind.rs` apply/rollback tests 3003-3652.

**SQLite-only, go away (scan counts, SQLite / total):**
- Engine: database_runtime 63/72, db 43/48, jobs 196/339, library 78/93, library_query_tests 11/11, library_delete_tests 5/5, jobs_search_tests 12/12, subscriptions 60/64, subscription_activity_read_tests 3/3, subscription_scheduler_tests 6/6, refresh_requests 29/35, tools 38/110, youtube_protection 17/26, media_cleanup 16/21, root_rebind 16/31, provider_metadata 14/15, playlist_index_tests 6/9, image_library 6/7, image_subscriptions 5/5, job_target_migration 5/6, image_recurring 4/4, instagram_subscriptions 4/4, video_libraries 4/4, voice_benchmarks 4/6, voice_cast_packs 4/4, voice_templates 4/4, subtitle_tracks 3/4, playlist_exclusions 2/2, playlist_metadata 2/2, provider_index 2/2, direct_http_progress_tests 2/2, tiktok_subscriptions 2/2, voice_library 2/2, voice_plans 2/2, voice_reference_candidates 2/2, voice_reference_curation 2/2, and one each in diagnostics, download_destination, image_batch_tracking_tests, localization_workspace_query, subscription_thumbnails.
- Desktop: `lib.rs` 7 of 78 (around 8468, 8485, 8986, 9121, 9147, 9259, 11053), `agent_control.rs` 9 of 33, `install_proof.rs` 4 of 7.
- Integration tests and examples: `engine/tests/provider_archiver_exact.rs`, `engine/tests/wp0027_smoke.rs`, and all eight `engine/examples/*.rs`.
- Bins: `voxvulgi_imported_identity_enrich.rs`, `voxvulgi_provider_title_repair.rs` (direct `rusqlite`), `voxvulgi_queue_identity_compact.rs` (uses `jobs::`); `voxvulgi_offline_bundle_prep.rs:70` and `voxvulgi_setup.rs:92` call `db::ensure_schema` and need that one call removed, not deletion.

## 9. Risks specific to this refactor, each with a check

| Risk | Concrete check |
|---|---|
| A path normaliser changes during a move, or two of the three get merged | N0 golden vectors pass before and after N2. Path gate (`wp0354_path_identity.py`) on a live-profile copy equals the MT-02 baseline after N2, MT-03, MT-04 and MT-05. |
| A probe-pool static is duplicated instead of moved, giving two pools and two caches | `grep -c "static MEDIA_PATH_PROBE_POOL" engine/src` is 1. Constant-pin test. Thread name string appears once. |
| NAS bounds silently change | Grep after each phase: 700 ms at `surreal_desktop_downloads.rs:213` and `surreal_desktop_subscriptions.rs:419`; 300 ms and 3 s at `root_rebind.rs:30/34`; 4 workers, queue 64, 1,500 ms in `media_probe.rs`. Deletion still refused on `Slow`/`Unreachable` at `surreal_desktop_library/files.rs:263`. |
| A seam's retired outcome is inlined wrongly: cancellation stops working, or a `?` that was unreachable becomes reachable | Before Z1, log on a profile copy whether `is_canceled`@27976 and `ingest_ytdlp_download_metadata`@29948 are hit by a SurrealDB download. After Z1, cancel a running download through the bridge and confirm the child process stops. |
| S6 is treated as mechanical; provider verification changes behaviour | Record `probe_trial_youtube_po_provider` output on a profile copy before and after Z1; it must be identical. |
| Quarantine move changes visibility so a different function resolves | Per-module test pass counts identical before and after each quarantine commit. No new warnings other than unused imports. |
| Kept code deleted with a quarantine child because the scan missed a `.method()` call | Z3 is one module per commit with E-check. Never delete a child while the parent still has a `sqlite::` path outside tests. |
| Alias and feature-root config files touched by a test | Tests use only tempdir `AppPaths`. Hash `config/root_aliases.json` and `feature_storage_roots.json` on the profile copy before and after each proof. |
| Frontend breaks on the diagnostics DTO shape after group A | Serialise `diagnostics_database_runtime_status` output to JSON before and after; byte-identical. |
| Error text changes when `Database` loses its `rusqlite` payload | Group C pin test passes before Z4; the literals are untouched afterwards. |
| Drift test loses its reference when `db::ensure_schema` is deleted | Step X fixture is generated and committed while SQLite still builds, and both tests pass against it before Z2. |
| 4KVDP import silently disappears | After Z4, run `legacy_archive_analyze` and the 4KVDP state import against a sample third-party database on a profile copy; confirm the source file hash is unchanged. |
| `sqlite_backup/` or `legacy_app.sqlite` touched | `surreal_desktop_runtime.rs:317-381` is not in any step's file list. Hash the backup before and after every proof. |
| Parallel agents collide | Only P1 edits `lib.rs`. Each group's file list above is disjoint. `subscriptions.rs` is D then S; `library.rs` is N1, N2 then L. |
| Uncommitted work lost | P0 before anything else. |

### Critical Files for Implementation

- `D:\Projects\LLM projects\VoxVulgi\product\engine\src\jobs.rs`
- `D:\Projects\LLM projects\VoxVulgi\product\engine\src\library.rs`
- `D:\Projects\LLM projects\VoxVulgi\product\engine\src\root_rebind.rs`
- `D:\Projects\LLM projects\VoxVulgi\product\engine\src\tools.rs`
- `D:\Projects\LLM projects\VoxVulgi\product\desktop\src-tauri\src\lib.rs`

Also central: `D:\Projects\LLM projects\VoxVulgi\product\desktop\src-tauri\src\surreal_desktop_mode.rs`, `D:\Projects\LLM projects\VoxVulgi\product\engine\src\database_runtime.rs`, `D:\Projects\LLM projects\VoxVulgi\product\engine\src\error.rs`, `D:\Projects\LLM projects\VoxVulgi\product\engine\src\subscriptions.rs`, `D:\Projects\LLM projects\VoxVulgi\product\engine\src\video_libraries.rs`, `D:\Projects\LLM projects\VoxVulgi\product\library-query\src\lib.rs`.

</topic>
