---
file_id: sourcing_manager_planning_20261203_context_02_scrape_task_lived_digest
file_kind: research_digest
updated_at: 2026-12-03
subject_task_root: "D:/Projects/Image_sourcing/lora_avatar_test_0007/task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8"
inspection_mode: read_only
---

<topic id="scope-and-method" summary="What was inspected, how, and what was not">

Read-only digest of one lived scrape task (`<T>` = task root above, `<id>` = `task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8`; subject: one K-pop idol; active 2026-05-18 to 2026-06-09, small touches 08-14/15; 586 git commits). Counts come from one-level listings, extension-filtered enumeration and JSONL parsing run on 2026-12-03. No task script was run, so "true" counts from `quota_report.py` are NOT verified.

NOT inspected: any image or video; cookie/credential files (`task_tools/credentials/`, `scratch/auth_20260607/x_cookies.txt`, `ig_cookies_clean.json`, parent-folder cookie files — names seen only); body of `task_rules.yaml` / `task_requirements.yaml` (key lists and RID names only); contents of the 547 + 101 + 140 + 749 review-batch folders (one sampled); most of the 3,255 files in `assistant_workspace/outputs`; `.git`; the vendored `bgutil-ytdlp-pot-provider`; `.facial/media/surrealdb` contents. Ad-hoc script purposes are from file names plus 18 sampled docstrings; the rest are name-inferred.

</topic>

<topic id="folder-layout-as-lived" summary="Designed folders versus where work really happened">

| Area | Designed purpose | Lived reality |
|---|---|---|
| `<id>.start_here.md` (33 KB) | "fast path" startup | 209 lines of stacked operator corrections; anti-shallow / anti-paperwork mandates restated in most sections |
| `<id>.task_state.yaml` (86 KB, JSON) | counts + next action | 58 top-level keys, ~27 of them `last_*` / dated correction blobs added run by run |
| `<id>.task_rules.yaml`, `.task_requirements.yaml` (~93 KB each) | rules | 42 RIDs, 13 dated 2026-05-25..06-08, each minted after a failure |
| `<id>.task_topology.yaml` | path registry | accurate; later registers `assistant_workspace/notes/*` and scratch tools as canonical |
| `logs/` | ledgers | 13 files, 4 are backups/migrations of the frame ledger |
| `state/` | lock, validation, epoch | 3 lock files (one orphan still `active:true`); validation report stale since 05-25 |
| `governance/`, `schemas/` | rule changes, approvals, 22 schemas | 59 + 51 rows with key names changing mid-file; schemas not enforced |
| `intake/accepted` | primary lane | 4,105 files + `operator_rejects/` 544 |
| `intake/supplemental_sub1080_unique_images` | <1080 lane | 656 files + 3 quarantine folders |
| `intake/supplemental_youtube_screen_grabs` | frame lane | 174,995 files in ONE flat folder |
| `intake/rejected` | 6 designed reject classes | 14 folders, 8 are ad-hoc dated correction folders |
| `intake/raw`, `pending`, `thumbnails`, `diagnostic`, `contact_sheets/*`, `review/_reference_subject` | pipeline stages | all EMPTY, never used |
| `review/batches` | review batches | 547 batch folders (candidates + `contact_sheet_NN.jpg` + `review_manifest.jsonl`) |
| `assistant_workspace/` | scratch | the real working area: `outputs` 3,255 files / 198 MB (2,115 jsonl, 976 json), `scratch` 100 dirs, `review_batches` 101, `agent_outputs` 338 files, `tmp` 44 one-off scripts, `notes` (the canonical timeline and account roster live here) |
| `supplemental_tasks/youtube_screen_grabs` | Task3 | `review_batches` 749 dirs of frames, `receipts` 98 files, `queues` 48 + 15 scripts, 4 `.bak` copies of its task yaml |
| `runs/`, `handoffs/` | run logs, handoffs | 59 logs (05-29..06-06); 6 handoffs (2 md, 4 json) |
| `app/` | app adapter | `castkit_codex`, `openrepose` both `enabled:false, status:not_defined_yet`; `app_sync_events.jsonl` 0 bytes |
| task root | — | 68 stray `q*.jsonl` / `q*.err` dumped by an agent |

Parent folder holds the generator (`init_task.py`, `build_spec_v0021..v0029.py`, 11 `image_sourcing_init_spec-idol_v00.19..29.json`) and cookie files with spaces in their names.

</topic>

<topic id="workflow-as-lived" summary="Reconstructed agent workflow and its phases">

Core loop (`start_here.md` "Required Work Loop", `notes/mining_playbook_and_lessons.md`):

1. Discovery: subagents or ad-hoc scripts emit seed JSONL (direct image URLs or status/page URLs) into `assistant_workspace/agent_outputs` / `outputs`.
2. `source_probe.py --seeds` fetches pages, extracts image URLs, range-reads headers for dimensions, writes `*_dimensions.jsonl` / `*_candidates.jsonl`, skips seen URLs.
3. `prepare_review_batch.py` downloads to a review dir, sha256, builds contact sheets and `review_manifest.jsonl`.
4. Agent views contact sheets, then sets `visual_review_status` per row — usually by writing a one-off `mark_*.py`.
5. Lane importer (`accept_review_batch.py` / `accept_sub1080_unique_image_batch.py` / `accept_youtube_screen_grab_batch.py`) copies to intake with canonical name, appends ledgers, bumps counts.
6. `quota_report.py --json`; append a free-form row to `source_expansion_matrix.jsonl`; add a `last_*` blob to `task_state`.

Phases: 05-18/19 name search + Kpopping/Shopify/press pages → 05-19..22 TwStalker mirror of X; video frames land in the primary lane (1,436 later migrated out) → 05-23/24 operator demands per-event mining; identity and video-cover corrections → 05-25 "full chronological restart" (`state/<id>.revisit_epoch.json`), parallel subagents → 06-06 anti-paperwork rewrite → 06-07 TwStalker blocked; operator supplies X/IG cookies; agent writes GraphQL enumerators → 06-08 fansite roster, 456-row event registry, ArcFace gate, Task3 "recall recovery" → 08-14/15 Facial attached; last insight: 638 review queues scanned, 19 growth candidates, all invalid.

Depth followed operator pushes, each leaving a dated rule: "under-yielding ... ~4 stills/event observed" against an operator ceiling of 100–300 (`task_state.primary_per_event_mining_next_pass_priority_surfaces`); "388 candidate rows ... 0 primary imports" (`operator_correction_execution_failure_20260525T035200Z`).

</topic>

<topic id="tool-inventory-task-tools" summary="task_tools/scripts inventory by function">

`task_tools/scripts`: 30 `.py` + 1 `.ps1` tools, 20 `test_*.py`, `face_id/` (3 py + README), `credentials/` (not opened).

| Function | Scripts (bytes) |
|---|---|
| Probe / resolve original | `source_probe.py` (34,762; page fetch, URL extraction, `name=orig` and WordPress-size normalisation, dimension probe, seen-skip) |
| Seed extraction | `expand_static_direct_seeds.py` (5,591), `twitter_status_media_seed_extractor.py` (5,694), `twstalker_profile_status_seed_extractor.py` (10,984, via `r.jina.ai` proxy), `shopify_variant_seed_extractor.py` (7,831), `merge_jsonl_manifests.py` (3,011) |
| Download + review batch + contact sheet | `prepare_review_batch.py` (12,735), `prepare_video_review_batch.py` (5,145), `prepare_supplemental_recheck_batch.py` (4,322), `prep_v3_batch_for_review.py` (9,795), `prep_v3_receipts_batch.py` (6,725), `headshot_review_sheet.py` (6,493) |
| Video download + frames | `youtube_v3_extract_runner.py` (11,995; yt-dlp + ffmpeg fps=4 + sheets) |
| Frame cull | `filter_supplemental_frames_by_sharpness.py` (3,369), `task3_stage_a_cull.py` (6,108; dhash cluster + sharpness), `rotate_review_batch.py` (3,746) |
| Review decision write | `mark_youtube_review_selection.py` (3,527), `task3_finalize_review.py` (2,733), `tag_headshot_review.py` (4,654), `apply_supplemental_recheck_batch.py` (5,005), `reconcile_candidate_reviews.py` (5,160) |
| Import / rename / ledger | `accept_review_batch.py` (21,715), `accept_sub1080_unique_image_batch.py` (14,013), `accept_youtube_screen_grab_batch.py` (16,890), `migrate_primary_screen_grabs_to_supplemental.py` (10,107) |
| Identity | `face_id/face_lib.py`, `build_reference_store.py`, `classify_batch.py` (InsightFace buffalo_l), `audit_primary_identity_evidence.py` (5,737; text evidence only) |
| Reporting / gates | `quota_report.py` (14,822), `static_queue_growth_preflight.py` (8,910) |
| Timeline | `build_event_registry.py` (8,052) |
| Auth / launcher | `convert_cookies_to_netscape.py` (2,270), `facial_project_cli.ps1` (1,106) |

Duplication inside the "official" set: 7 scripts each draw their own contact sheet with PIL; 3 importers; 6 batch-prep scripts; 5 scripts that write review decisions; sharpness is computed in 3 places. There is no lock tool, no validator script, no shared downloader, no perceptual-hash tool (`phash` is `"not_computed"` in all 8,626 `media_items` rows).

</topic>

<topic id="tool-inventory-adhoc" summary="Ad-hoc scripts in assistant_workspace and supplemental_tasks, duplication, replacement primitives">

173 ad-hoc scripts outside `task_tools` (vendored node_modules excluded): `assistant_workspace` 157 (`agent_outputs` 55, `scratch` 48, `tmp` 44, `scripts` 4, `outputs` 4, `notes` 2) + `supplemental_tasks/youtube_screen_grabs` 16. Many hard-code the absolute task root (e.g. `agent_outputs/build_discovery_leads.py`, `scratch/deeper_250607_discovery_driver.py`).

| Function | ~Count | Examples |
|---|---|---|
| One-off "set status on these manifest rows" / "append one receipt row" | 41 | `tmp/mark_agentK_sheet01_*.py`, `tmp/append_weibo_sina_receipt_*.py`, `tmp/closeout_agentK_rows_057_090_duplicates_*.py` (4 near-identical row-range clones, 4,999–5,226 B), `scratch/mark_b7.py`, `mark_b8.py` |
| YouTube discovery drivers (yt-dlp search loops + filter + finalize) | 33 | `scratch/youtube_discovery_subagent_*.py`, `deeper_250607_*`, `wave1b/1c/2a/2b/2c_discovery*.py`, `agent_outputs/_disc_250607_scratch/*`, `queues/goal_20260608/deep_discovery.py`, `fansign_discovery.py` |
| DCInside list/search/post crawlers + parsers | 25 | `agent_outputs/_dc_*.py` (4), `_dcmore_*.py` (7), `_f4_*.py` (11), `_cb_walk.py`, `scratch/sweep3_dcinside_harvest.py`, `auth_20260607/dc_download_review.py` |
| YouTube extract / prep / cull / import batch runners | 21 | `scripts/v3_round2_batch_runner.py` + `runner2.py`, `scratch/run_v3_extract_for_queue.py`, `import_batches_*.sh` (3), `queues/goal_20260608/recover_cull.py`, `recover_cull2/3/4.py` (1,956–1,957 B each), `redensify.py` |
| Naver blog probes | 16 | `agent_outputs/_deep2_scratch/*` |
| Seed builders / normalisers | 7 | `auth_20260607/build_event_seeds.py`, `build_fansite_seeds.py`, `build_window_seeds.py`, `scratch/agent_jsonl_to_seeds_20260529.py` |
| Contact sheet / montage builders | 7 | `scratch/headcrop_sheets.py`, `headcrop_sheets3.py`, `auth_20260607/date_scan.py`, `haru_contact.py`, `queues/goal_20260608/review_montage.py` |
| Authenticated account enumerators | 5 | `auth_20260607/x_media_enum.py`, `x_search.py`, `ig_enum.py`, `agent_outputs/_ig_fanacc_scratch/extract_picnob.py` |
| Reddit collectors | 3 | `_collect_reddit_summer.py` → `_deep.py` → `_deep2.py` (v2 exists because the un-checkpointed run was killed and "los[t] everything") |
| Misc downloaders, event-index appenders, queue additions | ~15 | `outputs/.../probe_download_static_candidates.py`, `scratch/append_public_event_index_20260529.py` |

Sharpest duplication: contact sheets are implemented ≥14 times (7 official + ≥7 ad-hoc, the latter name/docstring-inferred); review-status edits and receipt appends exist as 41 one-off scripts plus 5 official tools; HTTP fetch with sleep/UA is re-written in each sampled crawler; the two highest-yield tools (`x_media_enum.py`, `build_window_seeds.py`) live in git-ignored `scratch/` next to cookie files, yet `start_here.md` cites them as canonical.

Primitives that would replace all 204 scripts:

1. `http_fetch` (per-host pacing, Referer/UA profiles, retry, 403/429 → block record, completeness check for truncated bodies).
2. `account_enumerate(platform, handle, window)` → posts + media originals (X, Instagram, YouTube channel).
3. `search(platform, query)` → normalised lead rows (YouTube, X, web, DCInside, Reddit).
4. `page_extract_media(url, scope)` with article-body scoping.
5. `resolve_original(url)` (pbs `name=orig`, WordPress `-WxH`, CDN proxy decode, thumbnail detection).
6. `probe_dimensions(url)`.
7. `download(url)` → content-addressed store + sha256.
8. `dedupe_exact` (sha256 + canonical URL/media-id).
9. `cluster_near` (phash/dhash, review aid only, never auto-reject).
10. `video_fetch` + `extract_frames(fps)`.
11. `frame_cull` (sharpness + temporal cluster).
12. `identity_score` (reference + negative sets) → confident / reject / ambiguous / no_face.
13. `review_batch_open` + `contact_sheet` (one renderer, any tile/crop mode).
14. `review_decide(batch, item_ids, verdict, reason)` — replaces the 41 one-off marker/receipt scripts.
15. `import_to_lane` (rename, ledger append, count derived not stored).
16. `event_upsert` / `event_link(item, event)`.
17. `source_account_upsert` (typed roster).
18. `coverage_set(event, source_branch, status, evidence)` including `blocked` / `dry` / `saturated`.
19. `lease` (scoped, heartbeat, auto-expiry) instead of JSON lock files.
20. `report` (counts by lane/event/source, growth-candidate ranking, operator-reject reconciliation).

</topic>

<topic id="data-shapes-and-volumes" summary="Ledgers, field lists, row counts, example rows">

| Record | Path | Rows | Fields |
|---|---|---|---|
| media_items | `logs/<id>.media_items.jsonl` (25 MB) | 8,626 | `item_id,item_sequence,canonical_filename,current_lane,current_path,original_filename,sha256,sha256_prefix,phash,width,height,short_side,review_status,gate_result,visual_result,duplicate{},identity_evidence{},app_sync{},source{direct_url,source_family,source_status_url,source_account,event_date,event_label,event_id,event_type,seed_id,quota_bucket,source_video_id,...25 keys}` |
| media_events | `logs/<id>.media_events.jsonl` (11 MB) | 13,256 | `event_id,event_type,item_id,from_lane,to_lane,actor,event_at,reason` |
| sub1080 ledger | `logs/<id>.supplemental_sub1080_unique_images.jsonl` | 755 | 36 keys incl. `sub1080_sequence,direct_url,sha256,source{},visual_identity_status` |
| YouTube ledger | `logs/<id>.supplemental_youtube_screen_grabs.jsonl` (459 MB) | 176,372 | `screen_grab_id,screen_grab_sequence,canonical_filename,sha256,source{video id, event_label},quality_checks{},review_status` |
| source_expansion_matrix | `logs/` (1.6 MB) | 705 | nominal 15; actually 458 distinct keys in 175 key-sets |
| workflow_failure_log | `logs/` | 80 | `failure_id,failure_type,symptom,root_cause,impact,action_taken,severity,resolution_status,...` |
| insights_log | `logs/` | 324 | 16 keys; later rows use different keys (`finding`, `kind`, `summary`) |
| activity_timeline | `logs/` | 150 | 31 keys |
| public_event_index | `logs/` | 43 | 17 keys |
| event_registry | `assistant_workspace/notes/event_registry.jsonl` (480 KB) | 456 | 18 keys |
| reaudit queue | `state/<id>.accepted_visual_reaudit_queue.jsonl` | 1,495 | `queue_id,item_id,priority_score,reaudit_status,required_checks,risk_flags,...` |
| review manifest | `<batch>/review_manifest.jsonl` (up to 1,537 batch folders; 1 sampled) | per batch | 32 keys: probe fields + `review_filename,sha256,visual_review_status,visual_review_note,event_date,event_label,source_family,seed_id,revisit_seen_url` |
| seed row | `outputs/*_seeds.jsonl` | — | `seed_id,url,source_status_url,source_family,source_account,quota_bucket,target_specificity,identity_evidence_note,event_date,event_label,media_id` |

Example media_event (redacted): `{"event_type":"correction_reject","item_id":"item_<id>_0002987","from_lane":"accepted","to_lane":"operator_rejects_wrong_identity","actor":"assistant","event_at":"2026-08-15T08:46:44Z","reason":"...left in the accepted lane while 8 sibling items ... were already operator-corrected..."}`.

Example matrix row: `{"event_date":"250426","source_family":"youtube_fancam_multi_uploader","status":"exhausted_no_importable_net_new","note":"6 new videos ... (1411 survivors) but ALL rejected","next_action":"event3_exhausted"}`.

media_events types: accept 8,626; migrate-to-supplemental 2,538; `correction_reject` 2,026; 11 other types ≤15 each.

Count disagreement (UNVERIFIED which is right): `task_state.counts.accepted`=4,525 with `remaining_total`=17,147 (do not sum to the 19,000 target); `media_items` rows with `current_lane=accepted`=5,989 (the row field is not updated on correction; truth needs an event replay); files in `intake/accepted`=4,105; handoff quota 05-25 = 2,033; run log 06-06 = 2,047. Sub1080: state 712, ledger 755, files 656. YouTube: state 174,084, ledger 176,372, files 174,992.

</topic>

<topic id="timeline-and-coverage" summary="How events, coverage and exhaustion are recorded">

Four overlapping timeline artifacts, none joined to the media ledger:

- `logs/<id>.activity_timeline.jsonl` (150): `activity_id,date_start/end,date_precision,era,activity_type,search_terms,source_urls,mining_priority,mining_status,local_media_counts,next_mining_action`.
- `logs/<id>.public_event_index.jsonl` (43): `event_id` like `evt_250610_<slug>_20260606`, `source_families[]`, `source_links[{url,source_family,status,evidence,notes}]`, `local_media_counts{accepted_lane,task4_lane,rejected_lane,rows}`, `known_risks`, `next_probe_action`.
- `notes/summer_timeline_items_only_20260525.jsonl` (314 + meta row): guide rows with `confidence`, `subject_presence_assessment`, `search_terms`.
- `notes/event_registry.jsonl` (456; declared canonical 06-08): `event_id (evt_YYYYMMDD_NNNN),date_start,date_end,era,event_type,title_kr,title_en,venue,city,have_photos,photo_count,n_fansites,fansites[],caption_sample,label_status,label_source,source_evidence[],coverage_status{x_fansite,dcinside,theqoo_pann_instiz,korean_press,naver_blog_cafe,instagram,weibo,pinterest}`. Built by `task_tools/scripts/build_event_registry.py` from X-enumeration date clusters (tweet snowflake dates) + authority lists + captions; "175 -> 456+ events, 277 missed events recovered" (`insights_log`, 06-08).

Registry state: `label_source` authority 182 / caption 184 / none 90 (`unlabeled_photo_cluster`, `needs_label`); `photo_count` sum 10,285. Coverage cells: `x_fansite` have_photos 418 / not_started 38; **all seven other platforms are `not_started` on all 456 rows** — the matrix was created and never updated, although DCInside, press and Instagram were mined. The last row is another group's airport event (caption-derived date cluster), so the registry holds at least one non-target event.

"Exhausted" is recorded as free text: matrix `status` has 119 blanks plus dozens of one-off strings (`exhausted`=18, `exhausted_no_primary_import_below_gate_or_seen`=5, `duplicate_saturated_no_import`=4 ...); `source_family` has 579 distinct strings in 705 rows (307 in `media_items`), so per-branch roll-up is impossible. Also in handoff prose (`exhaustion_judgment`), `task_state` `last_*` blobs, and `summer_fansite_registry.json` → `checked_no_photo_or_video_only_2026_06_08`. Seen-URL memory = re-reading prior probe outputs (`--seen-file`), overridden by the revisit epoch (`--include-seen`).

Source/account registry: `notes/summer_fansite_registry.json`, 21 X accounts with `handle,uid,type (summer_dedicated|mixed_member|archive|official_group),note`; negatives in `notes/identity_negative_set.json`. Created only on 06-08, three weeks in.

</topic>

<topic id="naming-and-linkage" summary="File naming, foldering and image-to-event/source linkage">

- Primary and YouTube: `<task_id>.b0001.i<7-digit sequence>.s<sha256[:8]>.<ext>`; sub1080: `<task_id>.sub1080.i<7>.s<sha8>.<ext>`. Both lanes share the `b0001.i` pattern but separate sequence spaces.
- Folders are lanes, not events/sources; YouTube frames: 174,995 files flat.
- Review candidates: `NNN_<source_family_slug>_candidate.jpg`; frames `frame_NNNN.jpg` in `yt_v3_<videoId>_<stamp>/` with sibling `_stride_skip`, `_blurred_quarantine`, `_visual_reject`, `_picks`.
- Linkage lives only in the ledger row's `source{}`: `direct_url` set on 8,623/8,626 rows, `event_label` 2,569 (332 distinct free strings), `source_status_url` 1,931, `event_date` 1,529, `source_account` 1,167, **`event_id` 92 (18 distinct)**. No row references `event_registry` ids. 29 sha256 values occur in more than one `media_items` row.
- Operator rejection = moving a file into `intake/accepted/operator_rejects/`; agents later reconcile by appending `correction_reject` events.

</topic>

<topic id="failure-catalogue" summary="Recurring failures with evidence">

| Failure | Evidence |
|---|---|
| Shallow search, early "exhausted" | `handoffs/task3_event_day_handoff_20260529T134500Z.json`: "ALL 4 PICTURED-DAY BUCKETS EXHAUSTED"; ten days later `workflow_failure_log` (`shallow_discovery_and_premature_completion`): "found ~11 videos where 50+ exist ... declared other events 'saturated' ... after one keyword search each"; playbook: "~58,000 frames sat on disk" unused |
| Hand-picked source subset | playbook: event swept with ~7 fansites, full-roster resweep "+67"; each new account worth hundreds (832, 722) |
| Wrong identity imported | `start_here.md`: "~49 such frames (IVE members and other idols) were imported"; 544 files in `operator_rejects`; face-id build flagged 327 suspect accepted (`face_id/reference_store/meta.json`); 1,495-row re-audit queue |
| Wrong media class counted | 1,436 video frames migrated out of primary (05-21); `video_cover_images_counted_as_primary_original_stills` (sev high, 05-24); assistant crops quarantined (`intake/..._quarantine_assistant_crop_derivatives_20260523T010000Z`) |
| Blocks | TwStalker 403 (05-19, 05-21) then Cloudflare CAPTCHA incl. the `r.jina.ai` proxy, "nitter mirrors are dead/503" (06-07); YouTube "sign-in to confirm not a bot" (05-19); Reddit 429 backoff code; theqoo/fmkorea 403/429; Naver/Daum JS wall, Weibo and Pinterest login. Keyword hits in matrix: "403" 112, "429" 10 |
| Silent partial downloads | DCInside `download.php` returns 200 + full dimensions but truncated JPEG ("3.0-3.4MB of an 11.06MB transfer, lacked JPEG EOI", `insights_log`) |
| Tool-contract bugs | importer ingested `contact_sheet.jpg` (05-19); importer imported 0 because the status string was not in its accept list (05-20, again 05-21); `source_probe` default `--max-seeds 4` processed "4 of 56 seeds"; pbs URL spelling variants defeated dedupe |
| Lock contention | stale `run_state_lock` 05-20 and 05-24; orphan `state/primary_per_event_mining_sweep2.run_state_lock.json` still `active:true`; `runs/static_task124_sourcing_20260606T010930Z.log` "lock_race_repair"; operator: YouTube lock "can not take hostage of other lanes" (`operator_approvals`, 06-06); playbook: importer count lock "RACES under parallel imports → count drift" |
| Ledger repair / drift | `...screen_grabs.jsonl.bak_sequence_repair_20260525T155820Z` (108 MB), `.bak_ecsfix_002857Z` (388 MB); count disagreements above; `validation_report.json` still says `media_items_rows: 5911` |
| Paperwork over scraping | `task_1_2_4_static_rewrite_20260606.paperwork_over_scraping_violation`; 44 `tmp/` scripts on 06-06/07 whose only output is a receipt or a status edit |
| Low yield / duplicate churn | handoff 05-25: 224 probe rows → 2 fresh → 0 imported; sweep2 "12.5%" visual-accept; 08-15: 638 queues, 19 growth candidates, all invalid |
| Identity gate recall | face-id-only imported 114 frames from a video holding ~3,500; recall pass "+11,395" (playbook) |
| Lost work | un-checkpointed Reddit collector killed mid-run; `task_state` keys `subagents_timed_out_before_followup_probe`, `subagents_closed_running_without_output` |
| Performance | `prep_v3_batch_for_review` "opens every full-density frame (pure I/O, stalls workers)"; all-in-one probe "timed out" (run log 06-06); face-id CPU ~0.5–1 fps |

</topic>

<topic id="external-tools" summary="External tools and invocation">

- **yt-dlp**: root `q*.jsonl` are flat YouTube-search dumps (34 files written 05-26 13:35–13:43, 0–83 rows, `extractor: youtube:search`, keys `id,title,channel,uploader_id,duration,timestamp,playlist_*`; exact command not recorded). The sampled `q10.err` holds "Incomplete data received ... Giving up after 3 retries"; 21 more `.err` files have the same 288-byte size; 5 result files are empty. One query per file, results left unmerged in the task root. Channel enumeration `--flat-playlist --print`. Download in `youtube_v3_extract_runner.py`: `python -m yt_dlp --cookies <netscape>` or `--cookies-from-browser firefox`, `--js-runtimes node:<path>`, `--extractor-args youtube:player_client=mweb`, `-f` 1080-class video-only; needs a **bgutil PO-token HTTP server on :4416** (whole provider + node_modules vendored in `assistant_workspace/scratch/bgutil-ytdlp-pot-provider`); comment: deno "deadlocks" the n-challenge solve.
- **ffmpeg**: `-vf fps=4 -q:v 2` into the review dir; source video deleted after extraction.
- **X/Twitter**: first the TwStalker mirror (+ `r.jina.ai`), fxtwitter/vxtwitter status media; from 06-07 hand-written cookie-authenticated web GraphQL clients (`UserByScreenName`, `UserMedia`, `SearchTimeline`) with hard-coded bearer/feature flags and a list of 5 candidate query ids; paced by a `sleep_s` argument, `MAX_PER_TWEET` env.
- **Instagram**: cookie web API (`web_profile_info`, `feed/user`) in `ig_enum.py`; picnob mirror (640 px previews for some accounts).
- **Reddit JSON, DCInside (Referer + browser UA), Shopify CDN, press CDNs**: plain `urllib`; `requests` in one script.
- **Search engines**: the agent harness's WebSearch/WebFetch only ("US-only search backend doesn't index" Naver/Tistory, playbook).
- **Identity**: InsightFace `buffalo_l` on CPU; PIL; numpy.
- **Not found** (grep of all task and ad-hoc `.py`): gallery-dl, instaloader, snscrape, playwright, selenium, imagehash, archive.org clients. No browser automation was used.

</topic>

<topic id="facial-integration" summary="How the Facial app was attached">

- Attached late (2026-08-14), after scraping ended. `task_tools/scripts/facial_project_cli.ps1` (26 lines) calls `C:\Program Files\Facial\facial-cli.exe` (override `FACIAL_CLI_PATH`) with `FACIAL_WORKSPACE_ROOT`=task root, `FACIAL_IDENTITY_REF_DIR`=`assistant_workspace/facial_reference/summer` (4 jpg), `FACIAL_IDENTITY_NEG_DIR`=`assistant_workspace/scratch/memberrefs` (a git-ignored scratch folder).
- `.facial/` in the task root: `data/events.jsonl` (130 rows, 08-14..11-28; sources Service/Identity/ModelAction), `data/model_registry.json` (YuNet detector), `data/api/{commands,intents,processing,receipts,dead,state}` (26 receipts — a file-based command/receipt protocol), `lanes/lanes.json` (two empty `compare` lanes), `media/engine.json` (`surrealdb` 3.2.4, namespace `facial`), `media/thumbs` (256 shard dirs), `ui-snapshots/live-ui`.
- Intents seen: `media_tabs` 10, `media_folder_navigate` 8, `identity_gate` 4, `identity_status` 4, `ui_snapshot` 4, `get_state` 3, `media_db_status` 2, `set_workspace_root` 1, `set_copy_location` 1, `media_meta_list` 1 (failed: "command error media_meta_list"). One receipt shows a media tab with 51,486 rows restored from cache.
- `identity_gate`: the two sampled events (of four) hit one sub1080 file — `no_reference`, then `match` five minutes later. One `media_events` reason cites "the Summer facial reference (assistant_workspace/facial_reference/summer)".
- `.facial-media-retirement/wp-079-fresh-baseline-20260822/manifest.json`: Facial's media DB was retired and re-baselined in place (`operation: facial-media-database-retirement`, `source_deletion: never`, `timeline_proof: explicit-no-timeline-ledger-acknowledgement`).
- No joint found in the task folder: nothing links Facial records to `media_items`, events or the registry. The task's ArcFace gate (`task_tools/scripts/face_id`, 2,892 clean refs / 408 negatives) and Facial's identity model (`w600k_r50.onnx`) are separate stacks with separate reference sets. `assistant_workspace/facial_runs/` is empty; `app/` adapters are undefined.

</topic>

<topic id="implications-for-design" summary="What the evidence says the mechanical system must own">

- Depth as machine state: an event × source-branch grid with typed statuses and evidence, written by tools as a side effect. The hand-maintained grid stayed `not_started`.
- Account roster and event timeline were the highest-yield artifacts and arrived in week three; they belong before the first query.
- Counts derived from one event-sourced ledger; three stored counters diverged.
- First-class review-decision, receipt and lease commands; their absence produced 41 throwaway scripts and repeated lock repair.
- Controlled source vocabulary (579 free strings today) and mandatory `event_id` + account id at import (92 of 8,626 rows have an event id).
- Per-host block records naming the unblock requirement (cookie, region, referer).
- Two identity modes: per-frame scoring for mixed sources, bulk-accept for verified single-subject sources; operator rejects feed the negatives.

</topic>
