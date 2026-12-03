---
file_id: sourcing-manager-planning-20261203-context-03-vv-backend-digest
file_kind: research_digest
updated_at: 2026-12-03
scope: read-only inspection of the VoxVulgi backend at commit cbcfbb1 (main); no build, test, launch or network
path_aliases:
  E: product/engine/src
  T: product/desktop/src-tauri/src
---

<topic id="reading-guide" summary="How to read the references and what was not inspected">

References are `alias/file:line`. `E/` = `product/engine/src/`, `T/` = `product/desktop/src-tauri/src/`. Line counts were measured with a PowerShell line count over each crate's `src` folder; they include inline tests and `*_tests.rs` files.

NOT_INSPECTED (do not treat as fact): field-level shape of most tables (purposes below are derived from table names, indexes and the call sites cited); `E/tools.rs` internals (14,649 lines, tool install/provisioning); `E/config.rs` presets; `E/subscriptions.rs` and `E/surreal_desktop_subscriptions.rs` internals; recovery of `running` jobs after a crash (`begin_desktop_run`, E/surreal_trial_workers.rs:174); `product/engine/build.rs`; `vv_watch.ps1`; all frontend polling; contents of `target/`, `node_modules/`, `dist/`, `build_target/`, `pretrained_models/`, `third_party/` (they exist, skipped).

</topic>

<topic id="crates-and-size" summary="Three crates, no workspace; two files hold a quarter of the engine">

**Crates** (three separate packages, each with its own `Cargo.lock`; no workspace `Cargo.toml` at `product/` or repo root; `product/desktop/native/` is empty):

- `voxvulgi_library_query` (`product/library-query/Cargo.toml`): 2 files, **61 LOC**, serde only.
- `voxvulgi_engine` (`product/engine/Cargo.toml:1-35`): depends on `voxvulgi_library_query`; ureq 3.2, scraper, sha2, regex, url, uuid, zip, csv, trash, ffmpeg-sidecar, hound, windows-sys. No async runtime, no SurrealDB SDK (HTTP only). 4 binaries in `E/bin/`. `cc` build-dependency plus `product/engine/native/whisper_bridge.cpp`.
- `desktop` / `desktop_lib` v0.2.1 (`product/desktop/src-tauri/Cargo.toml:1-47`): depends on `voxvulgi_engine`; tauri 2, tokio (time only), sysinfo, webview2-com.

Dependency direction: `desktop` → `voxvulgi_engine` → `voxvulgi_library_query`.

**Size**

| Crate | Files | LOC | >1000 lines | >3000 | >10000 |
|---|---|---|---|---|---|
| engine | 153 | **123,646** | 30 | 4 | 2 |
| src-tauri | 32 | **18,778** | 4 | 1 | 0 |
| library-query | 2 | 61 | 0 | 0 | 0 |

Engine: `jobs.rs` 16,360 (13.2%) + `tools.rs` 14,649 (11.8%) = 25.1% of the crate. Everything is one flat module namespace (`E/lib.rs:1-110`, 100+ `mod` lines). src-tauri: `lib.rs` 8,845 (47.1%); with `surreal_desktop_mode.rs` 2,804 that is 62% in two files. 397 `#[tauri::command]` attributes (114 in `lib.rs`, 146 in `surreal_desktop_mode.rs`).

Engine top 30: jobs.rs 16360; tools.rs 14649; offline_payload_validation.rs 4096; surreal_parity_media_cleanup.rs 3388; root_rebind.rs 2453; image_batch.rs 2365; config.rs 2265; surreal_parity_library_transfer.rs 2049; surreal_parity_root_rebind.rs 1756; paths.rs 1688; surreal_parity_protection.rs 1632; surreal_trial_work_store.rs 1528; surreal_retry_rules_store_tests.rs 1501; surreal_parity_installed_sources.rs 1483; download_engines.rs 1390; surreal_trial_providers.rs 1373; surreal_trial_jobs.rs 1367; surreal_desktop_localization.rs 1339; surreal_trial_workers.rs 1332; translate.rs 1318; subscriptions.rs 1315; voice_benchmarks.rs 1314; surreal_desktop_library/files.rs 1244; tools_provider_lineage.rs 1223; voice_backend_adapters.rs 1188; library.rs 1181; youtube_protection.rs 1157; surreal_parity_jobs_write.rs 1082; surreal_desktop_subscriptions.rs 1048; surreal_parity_voice_library.rs 1023.

src-tauri (all 30 non-trivial files): lib.rs 8845; surreal_desktop_mode.rs 2804; surreal_desktop_bridge.rs 1087; startup_background.rs 1079; ui_preferences.rs 716; surreal_desktop_bridge_manual.rs 517; shell_paths.rs 438; surreal_desktop_sign_in_window.rs 387; surreal_desktop_commands_protection.rs 359; surreal_desktop_commands_jobs_write.rs 309; agent_snapshot.rs 251; surreal_desktop_commands_diagnostics.rs 248; surreal_desktop_commands_library.rs 188; surreal_desktop_commands_voice_library.rs 181; surreal_desktop_commands_jobs_read.rs 166; surreal_desktop_commands_voice_templates.rs 154; surreal_desktop_commands_root_rebind.rs 149; surreal_desktop_provider_probe.rs 147; surreal_desktop_commands_job_types.rs 143; surreal_desktop_commands_media_cleanup.rs 120; desktop_bootstrap.rs 107; surreal_desktop_first_launch.rs 106; surreal_desktop_commands_archive_admin.rs 99; install_proof.rs 60; surreal_desktop_commands_library_transfer.rs 34; surreal_desktop_commands.rs 33; agent_control.rs 25; phase2_transfer_delay.rs 11; main.rs 6; library_query_rows.rs 5.

Planning consequence: the store API is `impl SurrealTrial` blocks spread across ~45 engine files, and every feature so far was added inside the engine crate. A sourcing feature added the same way grows the 123k-LOC crate. `SurrealTrial::query` is `pub(crate)` (E/surreal_trial.rs:285), so a new crate cannot issue queries today without a visibility change or a narrow public store facade.

</topic>

<topic id="database" summary="Owned SurrealDB server over loopback HTTP; schemaless; partial write serialization">

**Server.** The app owns a pinned `surreal.exe` (286,978,048 bytes, `product/desktop/src-tauri/runtime/surrealdb/`; SHA-256 pin at E/surreal_desktop_runtime.rs:28). Launch line: `surreal.exe start surrealkv:surrealkv --bind=127.0.0.1:0 --default-namespace=voxvulgi_trial --default-database=copy --temporary-directory=surreal_temporary --deny-guests --deny-net --log=error` (E/surreal_desktop_runtime/windows.rs:89-92). Port is OS-assigned (`:0`) and discovered from the TCP table by PID (`owned_loopback_port`, windows.rs:281); no fixed port. Process is hidden, in a job object with kill-on-close (windows.rs:71-84, 188-195). Storage folder `<profile>/surrealkv`, profile lock file, local fixed drive required (E/surreal_desktop_runtime.rs:182-192, 280-290). Start timeout 45 s, new store 180 s, shutdown 180 s (runtime.rs:30-36).

**Client.** `SurrealTrial` (E/surreal_trial.rs:139-151): blocking `ureq` POST to `http://127.0.0.1:<port>/rpc`, Bearer token, `Surreal-NS`/`Surreal-DB` headers (:339-347); token renewed on 401 (:351-355). One request = one SQL string with params; response cap 32 MiB (:286). Timeout 60 s (300 s in a startup phase) (:8-9). Reads retried (2 tries, 3 at startup, sleep 2^n s); **a write is sent once, never retried** (:10-12, :296, :307-309). A transaction conflict surfaces as the string `SurrealDB transaction conflicted` (:331-333); only two callers retry on it (E/surreal_parity_jobs_write.rs:1057, E/surreal_parity_media_cleanup.rs:490). In-flight requests are tracked for slow-storage diagnostics (:14-48).

**Schema.** No schema file. Every table is `SCHEMALESS`. The base set is `const TABLES: [&str; 74]` with 36 indexes, data-model version 68 (E/surreal_desktop_bootstrap.rs:19, 31-55, 66-103), mirrored from the retired SQLite schema; rows keep that shape (`vv_id` instead of `id`, `vv_sqlite_rowid`; record key = joined primary key with `__` for 18 "native key" tables, else SHA-256 of the key) (:58-63, 122-153). Bootstrap verifies table count and per-table counts against the stored manifest `vv_migration:full` (:308-330), and tests pin `TABLES` to a fixture, so extending `TABLES` changes a checked contract. Post-v68 features instead add tables with `DEFINE TABLE IF NOT EXISTS` at feature start: `trial_worker_ticket` (E/surreal_trial_work_store.rs:848), `job_type_pipeline_followup` (E/surreal_parity_job_types/followups.rs:88), `library_transfer_run` (E/surreal_parity_library_transfer.rs:83), `trial_media_cleanup_stage` (E/surreal_parity_media_cleanup.rs:55), `trial_localization_run`/`trial_localization_active_run` (E/surreal_desktop_localization_run.rs:93-94), `trial_provider_subscription` (E/surreal_trial_providers.rs:220), `trial_provider_install_lineage` (E/tools.rs:4710), plus `trial_profile`, `vv_migration` (bootstrap.rs:202).

**Tables (74), purpose by name/usage:**
- Jobs: `job` (queue row and current attempt), `job_attempt` (archived attempts), `job_selected_download` (operator priority order), `meta` (key/value settings, queue flags, track budgets).
- Library: `library_item`, `library_download_lineage` (job/batch/subscription that produced an item), `ingest_provenance` (provider, source URL, rights note), `library_removal_history`, `library_removal_history_source`, `video_library` (library roots), `media_title_override`, `subtitle_track`.
- Tags: `tag`, `smart_tag`, `library_item_tag`, `library_item_smart_tag`.
- Source identity: `media_source_identity` (one row per canonical media), `media_source_alias` (URL variants), `media_source_membership` (media ↔ subscription), `media_source_association`, `playlist_exclusion` (operator-removed media), `media_availability_observation`, `media_import_evidence`, `media_import_enrichment_checkpoint`, `media_file_digest_cache`.
- Provider metadata: `media_provider_metadata`, `media_provider_metadata_observation`, `media_provider_metadata_repair_change`, `media_provider_metadata_repair_checkpoint`.
- Subscriptions: `youtube_subscription`, `youtube_subscription_group`, `youtube_subscription_group_member`, `youtube_subscription_archive_member`, `youtube_subscription_archive_rollup`, `instagram_subscription`, `tiktok_subscription`, `image_subscription`, `provider_subscription_item` (discovered members), `image_member_retry`, `subscription_activity_rollup`, `derived_projection_state`.
- YouTube protection: `downloader_outcome`, `downloader_outcome_rollup`, `downloader_policy_state`, `downloader_policy_transition`, `downloader_canary_lease`, `downloader_history_reset`, `youtube_protection_mutation_generation`, `youtube_archive_merge_intent`, `youtube_archive_merge_intent_failure`, `youtube_archive_carrier_cleanup_cursor`, `youtube_retention_continuation`.
- Tool installs: `provider_install_lineage`, `provider_install_owner`, `provider_installed_identity`, `provider_installed_identity_mutation_guard`.
- Media cleanup: `media_cleanup_run`, `media_cleanup_group`, `media_cleanup_file`, `media_cleanup_variant`, `media_cleanup_action`, `media_cleanup_reconciliation_candidate`.
- Localization/voice: `localization_workspace_item`, `localization_preview_active`, `localization_preview_publication`, `item_speaker`, `item_voice_plan`, `voice_cast_pack`, `voice_cast_pack_role`, `voice_library_profile`, `voice_library_reference`, `voice_template`, `voice_template_reference`, `voice_template_speaker`.

**Write serialization.** `SurrealTrial.writes: Arc<Mutex<()>>` (surreal_trial.rs:145) is a process-wide writer mutex shared by all clones, taken through `lock_trial_work` (E/surreal_trial_work_store.rs:836-840) or directly. It is used in 11 files (31 sites: worker claim/finish, queue, image acquisition, jobs write, library transfer, media cleanup, root rebind, runtime settings), while 45 files issue `BEGIN TRANSACTION`. Serialization is therefore partial: the rest relies on SurrealDB transactions with optimistic conflicts. There is **no write queue, batching layer or backpressure**; each call is a synchronous HTTP round trip from the calling thread. Ownership checks are done inside the transaction (`THROW` if the attempt no longer owns the work: E/surreal_trial_images.rs:18-33).

**Rules.** `[VV-DBRUNTIME-003]` (CLAUDE.md): filesystem, NAS, network, hashing and child-process work stay outside the write lock and write transactions. Code follows it for images: ffprobe and thumbnail run (E/surreal_trial_images.rs:691) before the writer lock is taken (:711). `[VV-STARTUP-001..004]`: database readiness precedes the bridge, workers and all background work. A new store starts with the queue paused (bootstrap.rs:24-28).

</topic>

<topic id="job-engine" summary="Lane dispatchers, per-track budgets, claim nonce, bounded child processes">

- **Types.** `JobType` has 22 variants (E/jobs.rs:487-510), including `download_direct_url`, `download_image_batch`, three `*_subscription_refresh_v1`, `import_local`, localization kinds. Status: queued, running, succeeded, failed, canceled (:464-470).
- **Tracks** (`JobTrack`, jobs.rs:531-541) and default budgets (:186-194): youtube_single 1, youtube_recurring 1, instagram_single 1, instagram_recurring 1, tiktok_single 1, tiktok_recurring 1, other_video 2, image_archive 1, localization 1. Budgets are `meta` keys (:177-185), re-read at most once per second (E/surreal_trial_workers.rs:31, 800-814). The global `jobs_max_concurrency` is not a dispatch limit (workers.rs:195-196).
- **Workers.** `SurrealTrialWorkers::start_desktop` (workers.rs:142-258) spawns one dispatcher thread per lane: Direct, Images, Localization, and Provider × {single, recurring} per provider (:214-232, 680-685), plus `surreal-maintenance` (:252). Each claimed job runs on its own OS thread (:864-892). Idle wait 1 s, 5 s after a claim error, on a condvar that `wake()` interrupts (:788-795). Lanes map to hard-coded job kinds and tracks (`Lane::claim`, :698-739); a new job family needs a new lane or an extension here.
- **Claim / ownership.** Claim is one transaction that flips `job.status` to `running` and stores `trial_claim_nonce`; finish and progress verify attempt number and nonce (E/surreal_trial_work_store.rs:303-447). Each queued job has a `trial_worker_ticket` row. No time-based lease or heartbeat was found; crash recovery of `running` rows is NOT_INSPECTED.
- **Retries.** In-place media retry: up to 2, after 30 s then 120 s, `attempt_no + 1`, prior attempt archived to `job_attempt` (work_store.rs:468-491), history limit 5 (jobs.rs:173). Scheduled retries by failure class (`RetryKind`: soon, local, unavailable, blocked, sign_in, challenge) with doubling waits, e.g. blocked 1 h → 1 day, challenge 1 → 3 days (E/provider_retry_rules.rs:19-85). Maintenance thread ticks every 60 s for auto-retry, held jobs, pending deletes, retention purge (workers.rs:959-1003).
- **Pause / cancel.** Pause = `meta` flag (work_store.rs:1302-1307). Cancel is a transaction on `job` (:1309-1354); a running job notices through a `canceled()` closure that re-reads the store at most every 350 ms (workers.rs:1054-1066).
- **Child processes.** `run_command_output_with_control_inner` (jobs.rs:6406-6431) pipes output, polls every 200 ms (:236, :6509), enforces a timeout and kills the tree via `taskkill` (E/cmd.rs:104-132). yt-dlp children are bound to an app-lifetime job object with kill-on-close (cmd.rs:370-460). Timeouts: yt-dlp download 7200 s, expand 900 s, Python model 3600 s, ffmpeg filter 1800 s (jobs.rs:224-245). Background spawns use `CREATE_NO_WINDOW` (cmd.rs:295-300). Shutdown joins dispatchers then job threads (workers.rs:506-520).
- **YouTube start gate.** Downloads on the two YouTube tracks share a start gate; refreshes run one at a time with a 5 s gap (workers.rs:34, 849-859, 908-943). Startup holds provider work until the yt-dlp update check and helper verification end, max 30 min (E/provider_start_gate.rs:1-18).

</topic>

<topic id="archivers" summary="What each archiver does, tools, sign-in, pacing, naming">

**YouTube** (yt-dlp). Singles and subscriptions (groups, archive members). Pacing arguments: `-N` (default 4), `--throttled-rate` 100K, `--sleep-interval`/`--max-sleep-interval`, `--sleep-requests`, `--limit-rate` (jobs.rs:228-230, 6028-6086); rate-limit retries 2 at 20–60 s (:233-235); recurring min interval 60 s + 60 s jitter, "update all" batch 25 (:218-222). Block handling: one durable policy row per (provider, auth fingerprint, runtime epoch); cooldown 1 h doubling to 6 h, released by a canary job (E/youtube_protection.rs:14-38; canary in claim, work_store.rs:343-345, 418-420). New video outputs are MKV only (jobs.rs:161-162). Staging name: `%(channel,uploader|misc)s_%(title).80B_%(id)s_<job id 8 chars>[_vvattempt-N].%(ext)s`, flattened to one basename; templates cannot choose directories (jobs.rs:7783-7859). PO-token/JS runtime handling (`--js-runtimes`, :5933) NOT_INSPECTED.

**Instagram.** Python script `resources/tooling/instagram_profile_enumerator.py` run in the app venv with an Instaloader module path (E/jobs/surreal_instagram.rs:398-405), one provider process at a time process-wide (:372-386), 90 s verify / 600 s refresh timeouts (:22, :86), version-pinned (:432-437). Posts, reels, stories; stories need a session (:81-85). Assets are identified `post:<shortcode>:asset:<n>` / `story:<id>` (E/library.rs:130-181) and downloaded from the returned CDN URL.

**TikTok.** Profile refresh = yt-dlp flat listing with `--sleep-requests 2` (E/jobs/surreal_tiktok.rs:150-152). Single video: embed resolution → direct transfer → yt-dlp fallback; with a session, yt-dlp with a staged cookie file (:75-135).

**Image archive** (page `image_archive`, job `download_image_batch`, track `image_archive`). Pure Rust crawler (`ureq` + `scraper`), **no external tool, no gallery-dl** (grep found none). `ImageBatchRequest`: start_urls, max_pages (default 1500, max 5000), delay_ms (default 350, max 10,000), allow_cross_domain, follow_content_links, skip_url_keywords, output_subdir, auth_cookie (E/image_batch.rs:19-22, 132-142). Breadth-first page crawl, same host unless allowed, 25 s request timeout, fixed desktop user agent (:24, 306-310), sleep `delay_ms` between pages (:530-531). Per image: collects URL variants (srcset best, thumbnail-parameter stripping, full-size guesses, Pinterest `/originals/`: :833-1003), skips profile/noise/thumbnail images, downloads variants, keeps the best, SHA-256 of bytes. Per-image retry ≤2, first after 30 s (:190, :489); HTTP 429 is classed as a cooldown reason (:1851) but there is no per-host rate limiter or backoff beyond that. Output: `<output>/<host>/images/<url stem>_<sha256 first 12><ext>` (:446-451, :1787); `image_manifest.csv` with columns `page_url,image_url,status,saved_path,bytes,sha256,variant_count,reason` (:2109) and `image_summary.json` (E/surreal_trial_images.rs:362, 377). Installed root: `<download dir>/images/job_<id 12 chars>` unless a folder was saved (workers.rs:641-650). Image subscriptions (kinds `web`, `pinterest`; refresh interval, max_pages, delay, stop/resume, consecutive failures: E/image_subscriptions.rs:5-52) are scanned every 60 s (workers.rs:28, 770-777); output subdir `image_subscription_<id>` (surreal_trial_images.rs:313-326).

Tracked acquisition (`ImageAcquisition` trait, image_batch.rs:199-215; store impl surreal_trial_images.rs:608-744): before download it claims a `media_source_identity`, reserves each URL variant as `media_source_alias`, refuses media the operator deleted; on success one transaction creates `library_item`, `ingest_provenance` (provider `image_archive`, source_url, `rights_note: "unspecified"`, attested_at_ms) and `library_download_lineage` (job, attempt, batch, subscription, track) (:698-719). This is several store round trips per image.

**Sign-in (WP-0355).** A second WebView2 window, InPrivate, own data folder `webview_sign_in/<provider>`, https only, pop-ups kept in the same private session (T/surreal_desktop_sign_in_window.rs:1-5, 35-82). Saving reads the provider's cookies, requires account cookie names, converts to Netscape text, stores it through the saved-session path, closes the window and deletes its data folder (E/jobs/sign_in_window.rs:85-120; T:93-100). Providers are fixed: youtube, instagram, tiktok (E/jobs/sign_in_window.rs:15-19). The window's label is in no capability and commands are gated to the `main` window (T/surreal_desktop_mode.rs:1935-1939). The bridge refuses per-subscription sign-in (T/surreal_desktop_bridge.rs:852-856). Generic image sites have only the raw `auth_cookie` field; the subscription path passes `auth_cookie: None` (surreal_trial_images.rs:326).

</topic>

<topic id="media-library" summary="Item model, identity, dedupe, thumbnails, tags; what is missing">

- **Item.** `LibraryItem` (E/library.rs:321-354): id (UUID), created_at_ms, source_type, source_uri, title (+ provenance/problem), media_path, duration_ms, width, height, container, codecs, thumbnail_path, file_status (`available` | `delete_pending` | `operator_deleted`, :257-259), lineage fields. Created by `prepare_media_item` (:658-788), which probes with ffprobe and makes a thumbnail, both best-effort.
- **Identity.** `canonical_media_source(url)` → (service, media_id, canonical_url): YouTube video id; Instagram post/story/profile; TikTok video/profile; **everything else is service `web` with media_id = the whole normalized URL** (library.rs:111-235). Identity key `<service>__<media_id>` (surreal_trial_images.rs:402-404).
- **Dedupe.** Exact only: URL identity and aliases, plus SHA-256 of bytes (library.rs:599-613; image run-level `seen_hashes`, image_batch.rs:326; media cleanup groups by digest and size, surreal_parity_media_cleanup.rs:1267). **No perceptual hash** (grep for phash/dhash/perceptual found nothing relevant). `PhysicalOutputGuard` prevents two transfers publishing the same path (library.rs:618-656).
- **Thumbnails.** One ffmpeg frame at a timestamp, scaled to ≤480 px wide (E/ffmpeg.rs:218-246); cache capped 512 MiB / 45 days (library.rs:317-318).
- **Source URL tracking.** `library_item.source_uri` (indexed), `media_source_alias.source_url`, `ingest_provenance.source_url`, membership snapshots (`source_url_snapshot`, surreal_trial_images.rs:40-42).
- **Tags.** Tables exist and are read by search and hydration (E/surreal_desktop_job_search.rs:35-45, 118-123; E/surreal_desktop_library/hydration.rs:70-77). The only write found is deletion with the item (E/surreal_parity_archive_admin.rs:96-97): **no tag-authoring path in the engine**.
- **Absent.** No notes, ratings, stored collections, people/subject/artist entities (grep over `E/` found only voice-preset `notes` and test strings). `LibraryCollectionSnapshot` is a query result (library.rs:62-66). Favorites arrive as a caller-supplied id list (T/surreal_desktop_bridge.rs:550); their storage is NOT_INSPECTED.

</topic>

<topic id="calendar-and-frames" summary="No calendar or event concept; frame extraction is thumbnail only">

No calendar, timeline, schedule-of-events or public-event entity exists in the engine (grep for calendar/timeline: no matches). The only time-based concepts are subscription refresh intervals and retry schedules.

ffmpeg use (E/ffmpeg.rs): `probe` (:74), single-frame `generate_thumbnail` (`-ss <t> -frames:v 1`, :200-246), audio extraction and concat (:259-423). **No multi-frame, interval or scene-based frame extraction exists.** The command runner with cancel/timeout (`run_output_with_cancel`, :18) is reusable for it.

</topic>

<topic id="agent-bridge" summary="Routes, command lists, auth, receipts, how to add a family, manual">

**Server.** `spawn_agent_bridge` (T/lib.rs:232-282): `TcpListener` on `127.0.0.1:0`, one OS thread per connection, 5 s read/write timeouts, hand-written HTTP parsing (:309-371). Writes `agent_bridge_port.txt` and `agent_bridge.json` {port, pid, started_at_ms, bridge_token}. Token = two UUIDs, per process (:236-241). Body limit 128 KiB for `/agent/command`, 16 KiB for the two UI routes; other routes allocate `Content-Length` bytes without a cap (:341-354).

**Routes** (single table used by both dispatch and capabilities, T/surreal_desktop_bridge.rs:79-99): GET `/agent/health`, `/agent/state`, `/agent/capabilities`, `/agent/manual`, `/agent/jobs_tracks`, `/agent/subscriptions_activity`, `/agent/provider_verify`, `/agent/localization_offline_proof`; POST `/agent/provider_verify`, `/agent/navigate`, `/agent/snapshot`, `/agent/dump`, `/agent/ui_audit`, `/agent/ui_action`, `/agent/command`, `/agent/subscription_status`, `/agent/freeze_event`, `/agent/freeze_dump`, `/agent/localization_offline_proof`.

**`/agent/command` lists** (bridge.rs:13-53):
- Reads (`commands`): jobs_list, jobs_list_live, jobs_detail, jobs_overview, jobs_groups_page, jobs_legacy_queue_classification, jobs_queue_control_get, library_list, library_get_many, library_query, library_collection_snapshot, library_query_rows, library_download_preflight, localization_workspace_query, item_outputs, item_artifacts_list_v1, item_qc_report_v1_load, youtube_subscriptions_list, instagram_subscriptions_list, tiktok_subscriptions_list, image_subscriptions_list, youtube_subscriptions_find_known_source, youtube_subscriptions_preview_output_dir, youtube_subscriptions_archive_stats, youtube_subscription_groups_list, subscription_videos_page, voice_templates_list, voice_templates_get, voice_cast_packs_list, root_rebind_dry_run.
- Queue writes (`queue_commands`, only when queue workers exist): jobs_queue_control_set, jobs_cancel, jobs_retry, jobs_enqueue_download_batch, jobs_enqueue_instagram_batch, jobs_enqueue_tiktok_batch, jobs_enqueue_image_batch, jobs_start_selected_downloads, {youtube,instagram,tiktok}_subscriptions_queue_one, {youtube,instagram,tiktok}_subscriptions_subscribe, {youtube,instagram,tiktok}_subscriptions_upsert, youtube_subscription_groups_upsert, youtube_subscription_groups_set_for_subscription, youtube_subscriptions_queue_all_active, youtube_subscriptions_queue_group, instagram_subscriptions_queue_all_active, tiktok_subscriptions_queue_all_active, instagram_subscriptions_delete, tiktok_subscriptions_delete, image_subscriptions_queue_one, image_subscriptions_queue_due, image_subscriptions_upsert, image_subscriptions_archive, {youtube,instagram,tiktok,image}_subscriptions_stop, {youtube,instagram,tiktok,image}_subscriptions_resume, subscription_videos_exclude, subscription_videos_restore, downloads_allow_again, jobs_enqueue_import_local, jobs_enqueue_asr_local, jobs_enqueue_translate_local, jobs_enqueue_diarize_local_v1, jobs_enqueue_localization_run_v1, jobs_enqueue_dub_voice_preserving_v1, jobs_enqueue_mix_dub_preview_v1, jobs_enqueue_mux_dub_preview_v1, jobs_enqueue_separate_audio_spleeter, jobs_enqueue_separate_audio_demucs_v1, speakers_upsert.
- Exports (`export_commands`): subtitles_export_doc_srt, subtitles_export_doc_vtt, item_export_source_media, item_export_mux_preview_mp4.
- Dotted manual reads (T/surreal_desktop_bridge_manual.rs:18-23): jobs.list, jobs.inspect, jobs.overview, jobs.logs, jobs.activity, jobs.search, downloads.presets, downloads.batch_members, library.query, library.selection, subscriptions.images.list, subscriptions.index, subscriptions.inspect, tools.youtube_provider_status, tools.voice_runtime_paths, operation.get.
- Dotted manual writes (:24-27): queue.pause, queue.resume, jobs.retry, jobs.cancel, jobs.purge_terminal_history, downloads.pacing, downloads.enqueue, downloads.start_selected, media.import_local. 21 further manual commands are listed as not served, with reasons (:33-55).

**Auth and gates** (bridge.rs:454-474): `bridge_token` must equal the process token (403); `operation_id` must parse as a UUID and `actor_id` be 1–80 chars (400); mutations are refused when live actions are disabled (`VOXVULGI_AGENT_LIVE_ACTIONS=0`, :250-265); queue writes need running queue workers (:627-630).

**Receipts: two different behaviours.**
- Underscore commands return `{"status":"completed","operation_id",…,"result"}` (:635-638). The operation id is echoed only: **no persisted receipt, no idempotency, `actor_id` is not recorded.**
- Dotted mutations write a receipt file `<base>/diagnostics/agent_operations/<sha256(actor\0operation)>.json` before and after execution (operation_id, actor_id, command, request_hash without the token, status running|completed|failed, timestamps, result/error); a repeated id with the same input returns the stored receipt, with different input 409; `operation.get` reads it (bridge_manual.rs:374-457). Some require an exact confirmation string `COMMAND:id1,id2` and 1–25 ids (:76-95).

`jobs_enqueue_image_batch` accepts only `urls` (bridge.rs:724-727); the richer `enqueue_image_request` exists in the engine (workers.rs:456) but is not exposed.

**Adding a command family (as the code is built):** (1) store function in an engine `impl SurrealTrial`; (2) name in the matching list constant; (3) match arm in `bridge_command` / `bridge_queue_command`, or in `manual::read` / `manual::write` for dotted commands with receipts; (4) for dotted commands, an entry in the manual's `commands` (a test requires every served dotted command to be described, bridge_manual.rs:464-469); (5) window command in a `surreal_desktop_commands_*.rs` file plus `generate_handler!` (T/surreal_desktop_mode.rs:2455). A bookkeeping write family that needs no queue workers fits neither existing write list as-is: `BRIDGE_QUEUE_WRITES` is refused in Safe Mode.

**Manual.** Source `product/desktop/src/lib/agentManual.json` (127,352 bytes): `schema_version`, `title`, `commands[61]` {name, read_only, effect, description, input_schema (JSON Schema)}, `endpoints[17]` {method, path, description}, `topics[32]` {title, body}. Embedded with `include_str!` (T/agent_control.rs:5), served by GET `/agent/manual`, rendered in the app by `product/desktop/src/components/AgentManual.tsx:2`. A feature chapter = new `topics` entries plus `commands` entries.

</topic>

<topic id="resource-safeguards-and-hot-spots" summary="Existing bounds and the loops that poll">

Existing bounds: per-track budgets; YouTube cooldown/canary and start gate; retry ladders; per-process single Instagram provider slot; image crawl page cap and page delay; child-process timeouts and job objects; diagnostics trace writer with a bounded queue of 2048 rows, 256 KiB row cap, 32/64 MiB rotation, 5 files / 24 h retention, drop counters (T/lib.rs:59-64, 2234-2241, 3437); thumbnail cache cap; job log rotation 50 MiB × 3, 30 days, 1 GiB total (jobs.rs:154-157); `tokio::sync::Semaphore(1)` on the job-activity projection (T/lib.rs:8459); store response cap 32 MiB.

Polling and repeated work to account for when adding lanes:
- Every lane dispatcher wakes at least every 1 s and issues a claim query; budgets re-read every 1 s (workers.rs:788, 800-814). 9 lanes today; each new lane adds one more polling loop against the store.
- Localization lane advances runs every 2 s (workers.rs:764-766); provider lanes check refresh schedules every 60 s (:754-761); image subscriptions every 60 s (:770-777).
- Each running job re-reads its row at most every 350 ms (workers.rs:1059); each child process is polled every 200 ms (jobs.rs:236).
- Event-loop skew thread sleeps 250 ms forever; runtime sampler every 30 s (T/lib.rs:3867-3872; T/surreal_desktop_mode.rs:2252-2257).
- Bridge: unbounded thread-per-connection (T/lib.rs:269-277).
- Out-of-process watcher supervisor, default interval 10 s (`product/desktop/src-tauri/watcher/vv_watch_supervisor.ps1:19`); it probes the store folder and bridge, never the database (CLAUDE.md, Sibling External Watch).
- SurrealDB port: one OS-assigned loopback port, found by reading the TCP table at start (windows.rs:259-281); no repeated port scanning found.
- Image tracking is chatty: several store requests per candidate image under the writer mutex (surreal_trial_images.rs:613-663).

Names searched: throttle/debounce/backoff/budget/semaphore. Found: track budgets, `--throttled-rate`, the semaphore above, retry waits. No generic rate-limiter or debouncer utility exists in the engine.

</topic>

<topic id="attestation-and-audit" summary="Who-did-what records that exist today">

- Agent operation receipts as files (dotted commands only), keyed by actor and operation (bridge_manual.rs:374-457).
- Actor constants `operator` / `assistant` for subscription status changes (E/subscriptions.rs:21-22); stop/resume records `stopped_by` (E/image_subscriptions.rs:42-46; bridge passes `"assistant"`, bridge.rs:811-814); a diagnostics trace row is written for a manual status change (bridge.rs:295-305).
- `ingest_provenance` per item: provider, source_url, rights_note, attested_at_ms (surreal_trial_images.rs:714-715).
- `library_download_lineage` per item: job id, attempt, batch, subscription, service, origin kind, track (:716-719).
- `job_attempt` history (5 per job) and per-job JSONL logs at `job_logs_dir/<job id>.jsonl` (bridge_manual.rs:173).
- `library_item.file_status_change_source` / `file_delete_method` (library.rs:340-343); `library_removal_history`; `media_cleanup_action`; `downloader_policy_transition` (tables; fields NOT_INSPECTED).
- Diagnostics trace (`diagnostics_trace.jsonl`) with `agent_ui_audit` / `agent_ui_action` rows (CLAUDE.md, Headless Agent Bridge).

There is no receipts table in the database and no uniform actor/operation stamping on rows.

</topic>

<topic id="naming-utilities" summary="Reusable naming and path helpers">

- `sanitize_filename_component` (ASCII alnum, `-_.`, max 80) and `bounded_direct_filename_stem` (72 bytes) (jobs.rs:11893-11918); `suggested_image_download_filename` → `<stem>_<job 8>.<ext>` (:11870-11891). Private to `jobs.rs`.
- `sanitize_name`, `sanitize_output_subdir`, `guess_extension`, content-hash file name `<stem>_<sha256[..12]><ext>` (image_batch.rs:662, 821, 1787, 2056). Private to `image_batch.rs`.
- yt-dlp template builder and validator that forbid rooted paths and traversal (jobs.rs:7758-7859).
- `sha256_of_file` (library.rs:599), `PhysicalOutputGuard` (library.rs:618-656), `isolated_directory` (workers.rs:616-622), `sanitize_folder_map` (three copies: subscriptions.rs:1152, instagram_subscriptions.rs:188, tiktok_subscriptions.rs:163).
- `AppPaths` central directory resolver, including `effective_download_dir` and `derived_item_dir` (E/paths.rs:355-884); `root_rebind` (2,453 lines) rewrites stored roots after a move.

No rename/move-and-track utility exists: files are named once at download, and the stored `media_path` is the link. No naming scheme carries subject, event or date.

</topic>

<topic id="planning-risks" summary="Gaps and constraints the plan must decide on">

Each item is evidenced in the topics above.

1. **Crate growth.** The store API is crate-private; a separate sourcing crate needs a public facade on `SurrealTrial` first.
2. **Write path.** No write retry, partial mutex coverage, no batching: bulk bookkeeping needs multi-row transactions and explicit conflict handling.
3. **Receipts.** Only dotted commands are idempotent and attributed; receipts are files, not queryable rows.
4. **Web image identity** is the full URL; duplicates across URLs are caught only by exact SHA-256 after download.
5. **No per-host rate limiter**, no sign-in for arbitrary sites; the agent image command exposes only `urls`.
6. **Tags cannot be written**; notes, subjects, events and collections do not exist.
7. **Base table list is contract-checked**; new tables follow the `DEFINE TABLE IF NOT EXISTS` feature-prepare pattern.
8. **Queue-bound gating** would hide bookkeeping writes in Safe Mode.
9. **Each new lane adds a 1 s polling loop** against the store.

</topic>
