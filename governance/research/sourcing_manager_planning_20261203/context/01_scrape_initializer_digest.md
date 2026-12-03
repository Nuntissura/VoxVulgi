---
file_id: sourcing-manager-planning-20261203-ctx-01-scrape-initializer-digest
file_kind: research_digest
updated_at: 2026-12-03
source_root: "D:/Projects/Image_sourcing/lora_avatar_test_0007 (external to this repo, read-only)"
abbreviations: "INIT = init_task.py; SPEC = image_sourcing_init_spec-idol_v00.29.json; TEST = tests/test_init_spec_contract.py; Bnn = build_spec_v00nn.py"
---

<topic id="scope-and-evidence" summary="What was read, what was not">

Read fully: INIT (1273 lines), B29, `task_request.json`, `image_sourcing_growth_first_event_scrape_template.md`, `startup_prompt_sub3950.md`. Skimmed: B21..B28 (docstrings, RID and policy keys), TEST (20 test names; lines 1-110 and 412-526). SPEC read selectively through `python -I` extracts: all schemas except `artifact_manifest_schema`; `fixed_embedded_rules` and `active_rules` truncated at 700-900 chars per entry; changelog, rid_registry, tool_contracts, init_algorithm truncated.

NOT read: any cookie file; any image; SPEC `placeholder_catalog`, `path_policy`, `uuid_policy`, `migration_policy`, `lesson_policy`, `artifact_manifest_schema`, most of `handoff_policy` and `cross_task_registry`; spec versions v00.19..v00.28 JSON (only their build scripts); `.git` history. The generated task folder was seen once as a non-recursive top-level name listing plus `task_tools/scripts` names; a second listing was declined by the operator, so `task_tools/` top level is NOT_INSPECTED. No file inside the task folder was opened.

</topic>

<topic id="initializer-steps" summary="What init_task.py does">

Stdlib-only Python, two-phase (INIT:38-52, 987-1269).

1. Resolve `--spec` (script-adjacent first, then cwd; INIT:137-149) and load JSON.
2. Neutrality preflight: fail if the spec contains an existing task-folder id, a concrete generated id, or an absolute path inside a skeleton (INIT:445-471).
3. If `task_request.json` is missing next to the spec: write an editable template with an `_llm_read_me` block and exit 0 (INIT:160-323, 1013-1028). Phase 2 = rerun the same command.
4. Validate request: no `REPLACE_WITH*` values, `project_code` regex, `task_id` parses and agrees with `project_code` (INIT:364-379).
5. sha256 of the spec file = `parent_init_spec_sha256` (INIT:1039).
6. Resolve ids. `task_id` taken from request/CLI or generated; `dataset_id`, `batch_id`, `run_id` always generated fresh (INIT:1043-1087).
7. Preflight: workspace root exists, is inside a Git worktree (INIT:474-488), is not itself a task root, target folder absent (INIT:1111-1124).
8. Create `workspace_root/{task_id}/`; create lock with `O_CREAT|O_EXCL` (INIT:644-671, 1134-1139).
9. Create folders from `task_topology_schema.skeleton.folders` (INIT:1165-1168).
10. Write `task_topology`, `task_state`, `task_rules`, `task_requirements` (skeleton deep-merged with the request: INIT:491-546), `artifact_manifest`, `app_adapter` via `{{PLACEHOLDER}}` substitution (INIT:551-579, 1200-1213).
11. Write every JSONL artifact EMPTY (INIT:1215-1224). Request seeds (`event_seed_policy.initial_events`, `initial_accounts`, `account_registry`) are only copied into `task_requirements`; no timeline, registry or matrix rows are created.
12. Export one JSON Schema per schema: only `required` names, `properties` all `{}`, enums under `x-enums` (INIT:924-960).
13. Render `start_here.md`, release lock, build validation report, re-render `start_here` (INIT:1231-1253).
14. Any exception: `rmtree(task_root)`, exit 3 (INIT:1255-1265).

Inputs: spec path, workspace root, request JSON (project_code, task_id, ordinals, subject, subject_slug, accepted_count_target, identity, inclusion/exclusion criteria, diversity_targets, source_preferences, 34 `workflow_options` booleans plus one threshold, event_seed_policy, routing_buckets). The checked-in request is still neutral: subject `UNSET`, target 0 (task_request.json:68-82); the real brief lives in `startup_prompt_sub3950.md`.

</topic>

<topic id="ids-and-naming" summary="Identifier and filename conventions">

| Thing | Pattern | Where |
|---|---|---|
| project_code | `^[a-z0-9_]{3,24}$`, default `cwb_isrc` | INIT:81; SPEC:1226 |
| task_id | `task_{project}_{ord4}_{ULID26}` | INIT:82 |
| dataset_id | `dataset_{project}_{ord4}_{ULID26}` | INIT:83, 1085 |
| batch_id | `batch_{project}_{task_ord4}_{batch_ord4}_{ULID26}` | INIT:84, 1086 |
| run_id, event/log ids | UUIDv7 | INIT:116-124 |
| timeline_event_id | `evt_000001`, sequential, opaque, never renumbered | SPEC:2516 |
| artifact file | `{task_id}.{artifact_kind}.{ext}` | RID-ARTFILE-001 |
| artifact handle | `{task_id}/{artifact_kind}` | RID-HANDLE-001 |
| media file | `{task_id}.b{batch:04d}.i{item_seq:07d}.s{sha256[:8]}.{ext}` | SPEC:1263 |
| handoff | `handoffs/{task_id}.handoff.{YYYY-MM-DDTHH-MM-SSZ}.md` | SPEC:2413 |

Media filenames and event folder names must contain no identity, group, source, date, event label or purpose terms (SPEC:1263 `forbidden_filename_content`; RID-EVENT-FOLDER-001). The filename never changes on lane moves; only `current_path` does. The original source filename survives only in `media_items.original_filename`.

</topic>

<topic id="generated-tree" summary="Folder topology and artifact files">

Task root (SPEC:2413-2533), all paths relative:

- Root: `{task_id}.task_topology.yaml`, `.task_state.yaml`, `.task_rules.yaml`, `.task_requirements.yaml`, `.start_here.md`. The `.yaml` files contain JSON (INIT:599-602).
- `state/`: artifact_manifest, validation_report, run_state_lock.
- `logs/`: media_items, media_events, source_expansion_matrix, activity_timeline, workflow_failure_log, insights_log (JSONL).
- `governance/`: rule_change_events, operator_approvals, source_account_registry (JSONL).
- `app/`: app_adapter, app_sync_events. `schemas/`: 22 schema exports.
- `intake/`: legacy flat lanes `raw`, `accepted`, `pending`, `rejected/{identity,quality,corrupt,duplicate,source_mismatch,below_gate}`, `diagnostic`, `thumbnails`; plus `intake/events/{evt_id}/{raw,accepted,pending,below_resolution,operator_rejected,rejected/...}` (declared as a layout pattern; folders created by agents later).
- `review/batches`, `review/_reference_{subject_slug}`, `contact_sheets/{sheets,manifests,selections}`, `handoffs`, `runs` (per-operation reject/restore manifests, command captures, JSONL quarantine), `task_tools/scripts`, `assistant_workspace/{scratch,notes,outputs}`.

</topic>

<topic id="data-model" summary="Record types and fields as specified">

**media_item** (SPEC:2054; "current image table", rewritten in place): item_id, project_code, dataset_id, task_id, batch_id, timeline_event_id, batch_ordinal, item_sequence, canonical_filename, original_filename, filename_stem, file_extension, current_lane {raw, accepted, operator_rejected, below_resolution, pending, rejected, diagnostic}, current_path, sha256, sha256_prefix, phash, width, height, short_side, gate_version, visual_result {pass, fail, unsure, not_evaluated}, requirement_result, gate_result, review_status {unreviewed, accepted, unsure, rejected, restored}, `source{source_url, source_page_url, source_title, source_family, collector_run_id, downloaded_at, source_license_status, source_access_method}`, `duplicate{duplicate_of_item_id, duplicate_decision}`, `app_sync{target_app, app_collection_id, app_record_id, app_import_status, app_last_synced_at}`.

**media_event** (SPEC:2170; append-only): event_id, dataset/task/batch ids, item_id, timeline_event_id, event_at, event_type {imported_raw, auto_gate_fail, accept_after_visual_and_requirement_pass, visual_unsure, visual_reject, route_below_resolution, operator_reject, correction_reject, restore, duplicate_exact_reject, app_sync}, from_lane, to_lane, actor {assistant, operator, tool, app}, gate_version, reason, `evidence{source_url, source_title, run_id}`, `paths{from_path, to_path}`.

**activity_timeline_event** (SPEC:4546; the timeline and the event index are one table): timeline_event_id, event_sort_key, event_date, event_date_precision {exact_date, month, year, unknown}, event_label, activity_type {official_sns_post, public_appearance, performance, fansign, fanmeeting, festival, music_show, press, magazine_or_brand, livestream, travel_or_airport, community_or_archive_drop, other, unknown}, timeline_status {confirmed, probable, unverified}, mining_status {unstarted, active, yielded, duplicate_saturated, wrong_or_noisy, blocked, dry, complete}, source_families_planned[], known_source_accounts[], source_seed_urls[], evidence_urls[], notes, created_at, updated_at.

**source_account_registry_entry** (SPEC:4504): account_entry_id, platform, handle, account_id, account_type {dedicated_single_subject, mixed_multi_subject, archive, general_or_community, official_group, unknown}, status {active, inactive, unverified}, note, added_at.

**source_expansion_event** (SPEC:2834; the "matrix" is an event log): source_event_id, timeline_event_id, source_family, run_id, command_ref, started_at, finished_at, status {not_started, running, useful, exhausted, blocked, rejected_path}, records_found, candidates_after_dedupe, accepted_after_gate, rejected_after_gate, blocker, next_action.

**Source enums** (SPEC:1425): source_family {news_outlet, photo_agency, fan_site, social_media, video_capture, search_engine_image, manual_drop, generated_diagnostic, other, unknown}; source_access_method {direct_url, paginated_listing, search_query, api_pull, operator_upload, mirrored_archive, unknown}; license status enum.

**State and control**: task_state (status, counts {raw, accepted, pending, rejected, diagnostic}, gate_version, next_action; SPEC:2373). task_requirements (deliverable target, identity {target_subject, group, other_members, same_name_people, excluded_eras}, criteria, diversity buckets, workflow_options, event_seed_policy, routing_buckets; SPEC:3213). task_rules (parent spec hash, fixed_embedded_rules, active_rules; SPEC:3410). run_state_lock (active, run_id, pid, command, started_at, last_heartbeat_at, finished_at, exit_code, expected_output_root, output_lane; SPEC:2796). validation_report (validation_state with 8 values, errors, warnings, next_required_action; SPEC:4452). artifact_manifest. reject/restore manifests (item_id, from_path, to_path, reason, notes; SPEC:2885). workflow_failure (phase, severity, failure_type with 16 values, symptom, root_cause, impact, action_taken, resolution_status; SPEC:2234). insight (SPEC:2315). rule_change_event and operator_approval (SPEC:4396, 4428). app_adapter and app_sync_event (targets `castkit_codex`, `openrepose`; adapters "not_defined_yet"; SPEC:3040). handoff_message (SPEC:3369). Cross-task registry: tasks.jsonl, artifacts.jsonl, subjects.jsonl, generated, non-authoritative (SPEC:827).

**Gate** (SPEC:1539): `gate_v1_short1080_face90_visible_identity` = short side >= 1080, face side >= 90, face visibility >= 0.7 (side-profile exception), identity == target, no mask over nose/mouth, no sunglasses.

**Named in rules but with NO record type**: leads / queued side branches; source branch (`source_branch_id`, six closed statuses; SPEC:4278); source-container inventory (`container_id`, `container_kind`, sampled, downloaded; B28:75); per-account-per-event `enumeration_record` (RID-EVENT-COVERAGE-COMPLETE "deterministic_check"); query shapes used; traceability receipt (template.md:138-156, advisory); progress counters; video source and frame timestamp.

</topic>

<topic id="rule-system" summary="What the rules force and how each is enforced">

Enforcement key: CODE = INIT enforces at init; TEXT-TEST = TEST asserts only that the wording exists in the spec; PROSE = agent discipline only.

| Group | What agents must do | Enforcement |
|---|---|---|
| Ids, naming, neutrality | Regex ids, task-id-prefixed artifacts, opaque media and event names | CODE at init (INIT:81-88, 445-471); PROSE for every media file written afterwards |
| Topology authority | Resolve all paths through task_topology; update it in the same locked write | PROSE (init-time existence check only: INIT:766-780) |
| Lock and write discipline | O_EXCL lock, 15 s heartbeat, 60 s stale, pid check; temp-then-rename; JSONL single-write append; in-place JSONL edits need lock + whole-file rewrite; bad lines quarantined (SPEC:976-1030) | CODE only inside INIT; PROSE for agents and their scripts |
| Lanes and transitions | 9 legal transitions, each lane move appends a media_event (SPEC:1635) | PROSE; `move_media` is a contract, no implementation beside the initializer |
| Quality gate, accepted count | gate_v1; count = accepted lane + passes + file exists + hash verified | PROSE |
| Timeline bootstrap | Build full public timeline first, as a compact queue, oldest-to-newest, stable ids | PROSE + TEXT-TEST |
| Event-first source graph | Each event is a media graph over 11 source families (official, press, fansite/credit accounts, status media, replies/quotes/reposts, hashtags, masterposts, mirrors, archives, image caches, CDN originals) | PROSE |
| Coverage and exhaustion | Enumerate every registry account per event window; run new-account discovery; source-native enumeration before "dry"; six query shapes; close per source branch; "operator-beatable" standard; partial stays partial | PROSE + TEXT-TEST |
| Evidence before conclusions | No event pinning or container rejection from thumbnails, titles, one keyword search; representative sampling | PROSE + TEXT-TEST |
| Dedupe | sha256 exact = reject; phash (Hamming <= 6 of 64 bits) clusters for review only; reject same URL, same source asset, crop/resize/recompress/thumbnail derivatives; keep same-event variation; old "seen" history must not block re-probing | PROSE; helper scripts told to self-check |
| Routing buckets | primary_counting; below_resolution (source-original, short side < 1080, non-counting); video_frame_noncounting (off by default); operator_rejected as feedback and first missing-file check | PROSE |
| Growth over paperwork | Continuous import; counters lead every report; backlog > 500 switches to review mode; no inventory-first stall; side branches queued; docs/tools before questions | PROSE + TEXT-TEST |
| Recovery | Git required; autocommit per batch; messages may carry evt ids only | CODE checks worktree at init (INIT:474-488); commits PROSE |
| Drift | task_rules pinned to spec sha256; byte-equal fixed rules | CODE compares hash once at init (INIT:824-826) |
| Governance | Rule changes append rule_change_events and operator_approvals; app_sync_events app-owned ("policy_only": SPEC:3040) | PROSE |

`workflow_options` holds 34 booleans mirroring these rules; INIT only copies them (INIT:529-537) and no code reads them.

</topic>

<topic id="spec-evolution" summary="v00.20 to v00.29 and the agent failure each patch implies">

By file mtimes, v00.21 through v00.29 were all produced on 2026-06-08 between 00:50 and 06:24: nine prose patches in under six hours. Spec size grew 184 KB (v00.19) to 255 KB.

| Ver | Added | Implied agent failure |
|---|---|---|
| 20 | Growth-first defaults, event-first graph, same-event variation, parallel lanes, duplicate-only queue skip, routing buckets | Agents produced paperwork and closed stale queues instead of images |
| 21 | source_account_registry artifact; RID-EVENT-COVERAGE-COMPLETE (B21:78, 113) | Event "done" after a hand-picked subset of accounts; multi-photo posts sampled, not enumerated |
| 22 | activity_timeline artifact, `evt_NNNNNN` folders, operator_rejected and below_resolution lanes, Git autocommit (B22:87, 165, 212-264) | No event structure; files vanished (operator moves, bad scripts, concurrent models) with no recovery; sub-1080 images discarded |
| 23 | Timeline is a queue not a report; coverage is not an import gate; growth counters first; minimal read path (B23:99-171) | Over-reaction to 21-22: agents polished timeline and registry, withheld imports, front-loaded ledger reading |
| 24 | phash = review aid; derivative-only rejection (B24:59-132) | Valid same-event shots rejected as near-duplicates |
| 25 | Helper tools must honor dedupe policy; backlog > 500 gives review mode; request template refreshed (B25:60-154) | Agent-written scripts auto-rejected by phash or embedding score; scraping outran review; stale template |
| 26 | Event-pinning evidence, container-rejection evidence, source-native enumeration, tool-first, partial is not exhausted, queue side branches (B26:65-218) | Dates guessed from thumbnails; whole videos rejected on thumbnail; keyword search called exhaustion; existing tools ignored; operator asked avoidable questions; scope wander |
| 27 | Operator-beatable discovery; imports do not close events; source-branch closure; six query shapes; coverage counters split from growth counters (B27:61-194) | "Found some, imported, next event"; operator found more media within minutes |
| 28 | Source-container inventory, branch-scoped, interleaved (B28:59-124) | Over-reaction to 27: inventory everything before downloading |
| 29 | Sampling minimum; below_resolution is not thumbnails; 21 guard RIDs added to the required list (B29:60-115) | One frame counted as "sampled"; thumbnails dumped into below_resolution; earlier guards were not part of the mandatory contract |

Pattern: patches alternate between "prove coverage" (21, 22, 26, 27) and "stop bookkeeping, import" (20, 23, 25, 28). Prose is being used to tune a control loop that has no stored state.

</topic>

<topic id="linkage-today" summary="What ties an image to task, artist and source">

- Image to task: filename prefix (full task_id), folder (`{task_id}/`), `media_items.task_id`.
- Image to event: parent folder `intake/events/{evt_id}/{lane}/` and `media_items.timeline_event_id`.
- Image to artist: nothing on the file by design. Only `task_requirements.identity.target_subject` for the whole task and the `review/_reference_{subject_slug}` folder. One task = one subject; group and other members are free-text lists.
- Image to source: `media_items.source.*` (URL, page URL, title, coarse family, collector_run_id). No account handle or registry id, no post/container id, no platform, no publish date, no video id or frame time.
- Lane = physical folder; `current_lane` and `current_path` duplicate it.
- Integrity: sha256 (8-char prefix in filename), phash, width/height.

</topic>

<topic id="weaknesses" summary="Observed weaknesses">

1. The rules that keep being patched (coverage, exhaustion, evidence, sampling, branch closure) are 100% prose. TEST checks that sentences exist (TEST:412-467), not behaviour.
2. The entities those rules reason about do not exist as data: source branch, container, enumeration record, lead, query shape, receipt. Agents cannot record what the rules require, and nothing can check it.
3. Three incompatible status vocabularies for "is this exhausted": timeline `mining_status` (8 values, includes `dry`, `complete`), matrix `status` (6 values, includes `exhausted`), branch `closed_statuses` (6 other values). The rules forbid words the enums still offer.
4. Stale flat-lane model beside the event model: `lane_semantics` and `legal_lane_transitions` omit operator_rejected and below_resolution (SPEC:1585, 1635); `task_state.counts` omits them; lock `expected_output_root` is `intake/raw` (INIT:659); app_adapter and reject-manifest skeletons use flat paths; accepted-count rule points at `intake/accepted`. Stale version strings: v00.19 (SPEC:3151), v00.17 (SPEC:827).
5. Contracted tools `validate_task`, `refresh_state`, `move_media`, `sync_app_adapter`, `refresh_registry`, `export_json_schemas` (SPEC:5006) are not beside the initializer and were not among the names seen in the task's `task_tools/scripts`. After init, validation, counts and `start_here` live status are never recomputed by shipped code. `task_tools/` top level NOT_INSPECTED.
6. Duplicated state: lane in folder + current_lane + current_path + media_events; counts in task_state + start_here; each rule in up to four places (fixed rule text, active_rules policy, workflow_options flag, start_here bullet; B29:73-163).
7. Size: per task an agent must load `task_rules` (~44 KB: 24 KB fixed + 16 KB active) plus `start_here` (~10 KB) before working; the 255 KB parent is for the initializer. Guard rules repeat near-identical sentences.
8. File-lock + whole-file JSONL rewrite does not suit parallel agents; the template itself asks for parallel lanes with a single ledger owner (template.md:116-124). Operator moves files by hand, which silently diverges from `media_items`.
9. Neutral names protect files but make folders unreadable without the ledgers; every lookup by artist, date, account or platform needs a JSONL scan. Dedupe is per task only; no cross-task or cross-artist hash index.
10. Real work already outgrew the spec. The startup prompt defines lanes absent from topology (`intake/supplemental_youtube_screen_grabs`, `intake/supplemental_sub1080_unique_images`, `supplemental_tasks/...`), an `ffmpeg fps=4` frame rule, a 1,200,000-frame target, headshot quotas and a 19,000 target (startup_prompt_sub3950.md:3-11). The spec's video support is one disabled flag and the `video_capture` enum value. The task root top level showed ad hoc `qNN_*.jsonl` / `qNN.err` files outside the naming rules.
11. Init seeds nothing: timeline and registry start empty even when the request carries seeds (INIT:1215-1224).
12. JSON Schema exports carry no types (INIT:934-941).

</topic>

<topic id="implied-primitives" summary="Operations an app should offer">

Subjects and tasks
- create_subject (names, aliases, scripts, group, members, same-name people); create_sourcing_task (subject, targets, gates, enabled buckets); get_task_brief (short, generated from state).

Timeline and events
- register_event (date + precision, label, activity type, evidence URLs); update_event_evidence / confirm_event; list_event_queue (next unworked, oldest first); set_event_status computed from branch states, not free-typed.

Sources
- register_source_account (platform, handle, id, type); register_source_family_branch for an event; record_enumeration (account x event window, enumerator, result counts); record_query_shape; record_new_account_discovery_pass.

Leads and containers
- record_lead (URL/handle/container, origin, event, queued vs follow-now reason); claim_branch / release_branch (actor id, heartbeat, expiry); register_container (kind, native id, owner, item count); record_container_sample (items or frames checked, what was tested).

Capture and import
- record_capture / import_asset (bytes, hash, dimensions, source URL, page URL, account, container, event, run id) with atomic naming; grab_video_frames (video id, fps, timestamps, parent container); dedupe_check (exact, same URL, same source asset; phash clustering as review aid, cross-task).

Review and routing
- prepare_review_batch / contact sheet; record_review_decision (accept, unsure, reject + reason, below_resolution, operator_reject) as one transaction that moves the file and logs the transition; restore_item; reconcile_filesystem (detect operator moves and missing files).

Closure and reporting
- mark_branch_exhausted with required evidence (enumeration ids, sample ids, blocker); refuse closure when evidence is absent; mark_branch_blocked; progress_counters (growth and coverage, computed); backlog_state (review-mode trigger).

Bookkeeping
- record_failure, record_insight, record_rule_change + operator_approval, write_handoff, validate_task, export / sync to downstream apps with receipts.

</topic>
