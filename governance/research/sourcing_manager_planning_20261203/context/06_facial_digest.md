---
file_id: sourcing-manager-planning-20261203-context-06-facial-digest
file_kind: research_digest
updated_at: 2026-12-03
subject_repo: "D:/Projects/LLM projects/facial"
method: read-only inspection of files; no build, launch, GPU, or network
---

<topic id="scope-and-evidence" summary="What was read and what was not">

Read: Facial `README.md`, `AGENTS.md` (= `CLAUDE.md`), `CODEX.md`, `facestart.cmd`, `topology.yaml` (lines 1-815, 900-1010 plus greps), `product/docs/MANUAL.md` (reference sections, lines 347-500, 659-690, 928-1031, 1992-2020, 2104-3050, 3244-3295), `product/Cargo.toml` (dependency grep), `product/src/media_db.rs` and `match_store.rs` (key and rekey functions only), folder listings. In the scrape task repo: `.facial/` and `.facial-media-retirement/` two levels deep, `lanes.json`, `model_registry.json`, `engine.json`, `manifest.json` (first 70 lines), receipt kinds. CUI Studio: top-level listing, `codex.md`, `README.md` lines 277-346 and heading grep.

NOT_INSPECTED: `governance/source_app_registry.yaml` (read was rejected by the operator; not retried), `governance/existing_app_audit.md`, `specs/app-spec.md` (171 KB; grep only), `product/plugins/*/metadata.json`, `governance/taskboard.yaml` body, `build-artifacts/`, `worktrees/`, `train-ui-preview.html`, any image, any runtime behaviour. Nothing below was proven by running Facial.

</topic>

<topic id="what-facial-is" summary="Purpose, stack, storage, maturity">

- **Purpose** (`README.md:3-22`): local desktop app merging face quality, identity and dedupe behaviours from five source-app families into one Rust workflow, fronted by a book-style media browser (Library panel + Viewer panel, persistent folder tabs).
- **Stack**: Rust; GUI `eframe/egui` 0.27; embedded SurrealDB `=3.2.4` with `kv-surrealkv`, engine owned by a hidden child process (`CODEX.md` FACIAL-DBOWNER-001); ONNX inference through `tract =0.23.5`; LibVLC for video; no Python at runtime (`CODEX.md` section 4). Two binaries: `facial.exe` (GUI subsystem) and `facial-cli.exe` (console) (`topology.yaml:106`).
- **Version**: 0.1.11 (`topology.yaml:4`; `installer/facial-portable-0.1.11.exe`, `facial-setup-0.1.11.exe`). 89 work packet files (WP-001..WP-089). Taskboard holds a mix of `completed` and `in_progress`.
- **Maturity by area**: Media browser, review queue, identity gate, lanes, Timeline tab are documented as implemented. **Match** (People/recognition) is `implementation_in_progress_activation_fail_closed` (`topology.yaml:605`); WP-086, WP-087, WP-089 unfinished; calibration `external_results_pending`.
- **Tabs** (`MANUAL.md:661`): Media, Match, Timeline, Project, Quality & IQ, Identity, Duplicates, Run, Compare, Manual.
- **Roots**: `repo_root` (install) is separate from `workspace_root` (the project being processed). All runtime state defaults to `<workspace_root>/.facial/`. Selected by GUI, `FACIAL_WORKSPACE_ROOT`, config, or `facial-cli set_workspace_root --path DIR`. Installed default workspace is under `%LOCALAPPDATA%\Facial`.
- **Repo extras**: `worktrees/` exists (`_sorted_demo`, `default-project`); `build-artifacts/` exists; sibling folders `facial-worktrees` and `facial-match-calibration-dropoff` exist beside the repo (NOT_INSPECTED).

</topic>

<topic id="features" summary="Sorting, identity, dedupe, quality, metadata, review">

- **Pipeline runs** (`MANUAL.md:2566-2590`, `2963-2973`): feature keys `plugin:feature` from families `facet`, `python-ofiq`, `deepface`, `imagededup`, `ediffiqa`. Named keys seen: `facet:quality_pass`, `facet:duplicate_pass`, `facet:burst_blink_pass`, `facet:diagnostics_pass`, `python-ofiq:scalar_quality`, `deepface:detect`, `imagededup:hash_duplicates`, `imagededup:cnn_duplicates`, `imagededup:remove_candidates`. Output per run: `results.json` plus `<plugin>/<feature>/<feature>.json`.
- **Quality scoring**: 0-100 score and band `excellent/good/usable/weak/reject`; documented as triage heuristics (`MANUAL.md:2131-2150`).
- **Buckets**: `sort_run` copies a finished run into **keep / review / cull** from on-disk verdicts; copy-only (`MANUAL.md:3026-3037`). No user-defined bucket taxonomy.
- **Identity gate** (`topology.yaml:167-201`): ArcFace + bundled YuNet, alignment required, 512-d embeddings, default count threshold 0.9. `identity_gate_dir` writes deterministic `identity_gate.csv` + `manifest.json` (schema 2) with columns such as `face_crop_sharpness`, `yaw_estimate`, `hair_color`, `eyes_open`. Optional PIPNet 98-point landmarks.
- **Dedupe**: hash and CNN duplicates via run features; `identity_dedup` = ArcFace-cosine greedy clusters with a recommended keeper, deletes nothing, 20k-image cap.
- **Anchor tooling**: `render_eval`, `calibrate_threshold`, `anchor_montage` (`topology.yaml:223-231`).
- **Review queue** (WP-016, `topology.yaml:203-221`): accept / reject / hold per image, sha256 image IDs, shards claimable by parallel agents, append-only ledger, montages with ID-keyed maps, Kohya export with lineage manifest.
- **Media metadata** (`MANUAL.md:996-1031`): notes (free text), tags (normalised words), multi-colour labels with stable IDs, favourites. No star ratings found.
- **Search**: name / fuzzy / semantic (CLIP ViT-B/32), chips `tag: label: kind: note: fav: person:`, `!`/`-` negation.
- **Bulk actions**: select mode, contact sheet, `move_to`, `copy_to`, recycle-first delete, rename, export sheet PNG, receiving-pane drag filing.
- **Match** (`topology.yaml:752-803`): Person / Look / TrustedTemplateSet / FaceObservation; assignment states `suggestion`, `committed_strict_automatic`, `operator_confirmed`; unnamed face groups; video tracks; corrections with undo.
- **Timeline** (`topology.yaml:388-416`, `MANUAL.md:1992-2019`): read-oriented projection over a timeline project's canonical Obsidian stores (`timeline-data/event-registry.jsonl`, `artifact-registry.jsonl`, `source-registry.jsonl`, `planned-events.jsonl`), found by walking up to `timeline-maintenance.yaml`. Views: overview, events, planned, sources, coverage. Group and member chronology.
- **Runtimes and GPU**: identity gate is `tract-0.23.5/cpu` (`topology.yaml:170`). `Cargo.toml:48-54` enables tract `cuda-13000` and vendors `tract-cuda`/`cudarc`, but `acceleration_promotion` is pending (`topology.yaml:680`). GPU is optional; CPU is the proven path. Models are operator-provisioned, not bundled in installs; `product/models/` in the repo holds `w600k_r50.onnx`, `det_10g.onnx`, `yunet_2023mar.onnx`, `pipnet_r18_wflw_98.onnx`. No CLIP ONNX file is in that folder, so semantic search would fall back there.

</topic>

<topic id="agent-tool-surface" summary="CLI, file queue, intents, headless operation">

There is **no HTTP bridge, socket, or MCP server** (`MANUAL.md:2675`). Three structured routes:

1. **`facial-cli <kind> [--flags]`**: one command, receipt JSON on stdout, exit 0/1. Never opens the GUI.
2. **File queue**: drop `<api_root>/commands/<action_id>.json`, drain with `facial-cli run-queue --once|--watch`, read `<api_root>/receipts/<action_id>.json`. `<api_root>` = `<workspace_root>/.facial/data/api`. Envelope: `action_id`, `protocol_version` 1, `actor`, `issued_at`, flat `kind` plus fields. Receipt `status`: `ok | error | accepted | applied | rejected`. Idempotent per `action_id`.
3. **UI intents**: same envelope, persisted to `intents/`, applied by a running GUI one per frame, then a terminal receipt. Background-safe; models must not focus or raise the window (`CODEX.md` section 7.2). Live GUI launch for automation: `facial.exe --background`.

Backend kinds that run fully headless:

- State: `get_state`, `set_workspace_root`, `set_copy_location`, `list_features`, `list_models`, `list_worktrees`.
- Runs: `start_run --project --image --feature [--in-place]`, `get_run_status`, `get_run_summary`, `list_artifacts`, `read_artifact`, `sort_run`.
- Identity: `identity_status`, `identity_provision`, `match_faces --image`, `identity_gate --image`, `identity_gate_dir --dir`, `identity_dedup --dir [--threshold]`, `render_eval`, `calibrate_threshold`, `anchor_montage`.
- Review: `review_init`, `review_claim`, `review_decide`, `review_status`, `review_montage`, `review_export`.
- Lanes (parallel folder batches): `list_lanes`, `set_lane`, `scan_lane`, `scan_all_lanes`, `claim_lane`, `release_lane`, `lane_status`, `start_lane_batch`, `start_all_lane_batches`.
- Media metadata: `media_meta_get|set|list`, `media_db_status`, `media_labels_list`, `media_label_create|update|delete|assign`, `media_fav_add|remove|list`, `thumbs_gc`, `media_index_build`, `media_semantic_search`.
- Match: `match_status`, `match_grouping_dry_run`, `match_calibration_verify`.
- Timeline: `timeline-ledger init|doctor|status|list-sources|propose-source|propose-source-batch`.
- Inspection: `ui-inspect [--out DIR] [--tab VOCAB]` (headless PNG/SVG/layout JSON), `controller-probe`.

Live-GUI intents: `select_tab`, `set_project`, `set_features`, `import_paths`, `start_run_ui`, `ui_snapshot`, `media_tabs --action …` (open, select, move_to, copy_to, delete_selected, set_sort, …), `media_set_folder`, `media_search`, `media_select`, `media_folder_navigate`, `media_video_control`, `match_intent`, `match_correction`, `match_maintenance`.

Addressing: a job is a `run_id` or review `session` ID; a library is a `workspace_root`; a file is a path; a person is a stable Person ID; every action has an `action_id` and optional `actor`.

Constraints: a copy/output location must be set before any run or sort (`MANUAL.md:3020`). While the GUI is running it holds the media database; backend `media_meta_*` returns an error receipt, so live sessions must use intents (`topology.yaml:507`). Built-in manual: `product/docs/MANUAL.md` (263 KB) and the Manual tab.

</topic>

<topic id="data-model-and-footprint" summary="What Facial writes, how it identifies an image, rename behaviour">

Observed in the scrape task repo `D:\Projects\Image_sourcing\lora_avatar_test_0007\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8` (the task folder itself is the Facial `workspace_root`, per `manifest.json`):

```text
.facial/
  data/      api/{commands,dead,intents,processing,receipts,state}  events.jsonl (133 KB, last write 2026-11-28)  model_registry.json
  lanes/     lanes.json (two empty default lanes, schema 1)
  media/     surrealdb/  thumbs/ (256 shard folders)  engine.json
  ui-snapshots/live-ui/
  worktrees/ (empty)
.facial-media-retirement/
  wp-079-fresh-baseline-20260822/  cold-backup/  quarantine/  manifest.json
```

- `engine.json`: `{"database":"application","engine":"surrealdb","engine_version":"3.2.4","namespace":"facial","schema_version":1}`.
- 26 receipts: `identity_gate` x4, `identity_status` x4, `get_state` x3, `media_db_status` x2, `media_tabs` x5, `media_folder_navigate` x4, `ui_snapshot` x2, `set_copy_location` x1, one `media_meta_list` with status `error`.
- `manifest.json`: WP-079 retirement of the old media database, status `ready-for-clean-initialization`, `source_deletion: never`. It records the raw workspace at 2026-08-22 as **2,422,993 files, 5,193 directories, 571.75 GB**. `CODEX.md` section 8.4 states the clean baseline started with zero notes/tags/labels/favourites, so earlier Facial metadata for this task repo sits only in the quarantine and cold copy.
- Nothing is written beside individual images: no per-image sidecars by default. Only explicit Match XMP export writes `.xmp`.
- In-place runs write to `<source parent>/.facial/runs/<run_id>/`; copy-mode runs to `<copy location>/runs/<run_id>/`.

Image identity differs per subsystem:

| Subsystem | Key | On rename or move by another tool |
|---|---|---|
| Media notes/tags/labels/favourites | casefolded, slash-normalised, workspace-relative path (`media_db.rs:2226-2248`) | Row stays on the old key. `media_db.rs` exposes no rekey function, so the new path starts with no metadata. Runtime behaviour NOT_INSPECTED. Moving the whole workspace is safe. |
| Thumbnails | sha256-sharded cache | Regenerable. |
| Review queue | sha256 content ID plus stored path | Export re-verifies sha256; changed or missing files are reported and never copied. |
| Match | `media_key` plus `media_fingerprint` (sha256) | `rekey_media` preserves faces and assignments only when the caller proves an unchanged fingerprint (`match_store.rs:8197-8229`). |
| Lanes | stored file path list | Stale until `scan_lane` runs again. |

</topic>

<topic id="integration-points" summary="Hand a folder over, get decisions back">

A workable hand-off using only documented commands:

1. Point Facial at the folder. Per-process `FACIAL_WORKSPACE_ROOT` avoids changing the operator's saved workspace; `set_workspace_root` persists it. Whether a persisted change affects an already running GUI is UNVERIFIED.
2. `identity_gate_dir --dir DIR` gives `identity_gate.csv` + `manifest.json` (verdict, framing, face box, sharpness, yaw).
3. `identity_dedup --dir DIR` gives duplicate clusters with a recommended keeper.
4. `review_init --dir DIR --gate-manifest PATH --clusters PATH` creates a session; images get sha256 IDs.
5. Decisions by agents (`review_decide --decision accept|reject|hold --reason --actor`) or by the operator in the GUI; `review_status` returns funnel counts and conflicts.
6. Read decisions from the session store: `session.json`, `images.json` (sha256 id, path, shard, metadata, cluster_id), `ledger.jsonl`.
7. `review_export --out DIR --name NAME` gives Kohya layout `<repeats>_<name>/` plus `dataset_manifest.json` (source to exported lineage, per-file hashes).

Other formats: run `results.json`; `sort_run` result JSON (`keep, review, cull` counts and dirs); Match identity export "canonical plain JSON v1" (People, aliases, Looks, face regions, provenance; no embeddings); XMP sidecar export/import (import is staging only); `timeline-ledger propose-source` (Facial itself fetches the HTTPS URL and stores the capture; it accepts no worker-authored manifest).

Missing for a sourcing manager: no import of a provenance manifest (source URL, scrape job, capture time per image); no per-image external ID field; no webhook or push; no query of Media metadata while the GUI is open except through intents.

</topic>

<topic id="cui-studio-sorter-light" summary="The second sorter, inside the LoRA trainer app">

Facial's docs, specs and governance contain **no reference** to CUI Studio or a sorter light (grep over `*.md, *.yaml, *.json, *.toml`). The only adjacent text is `governance/backlog_field_feedback.md:142-182`: Facial must not reinvent Kohya/training; ComfyUI orchestration belongs to `comfyui-workbench`.

Found on disk: `D:\Projects\LLM projects\cui-studio` (Tauri app; top level: `src/`, `src-tauri/`, `index.html`, `README.md` 267 KB, `RESEARCH.md`, `codex.md`, `cuisstart.cmd`, `docs/`, `scripts/`, `test/`, `release/`, `wdio.sorter-link.conf.ts`). Worktrees beside it: `cui-studio-wt-sorter`, `-crop`, `-inspector`, `-lora`, `-primitives`. Governance lives in `../comfyui-workbench` (`cui-studio/codex.md:3-8`). `cui-studio/codex.md` does not mention Facial.

Sorter (`cui-studio/README.md:277-346`):

- Sorts one folder of photos of one person into operator-named buckets (close-up, three-quarter, full body) plus built-in **Unsure**, **Don't use** (`_revoked`), **Not her**.
- Originals are only read. **Apply sorting** copies and renames to `<batch>_<bucket>_<number>.<ext>`.
- Project = person. **Export to training** writes `worktrees/<project>/sources/sorted/buckets/<bucket>/…`, `person-photos.jsonl` keyed by sha256, `person-buckets.jsonl`, `person-batches.jsonl`, `exports/export-NNNN.json`, `export-log.jsonl`.
- People check counts faces and sets aside multi-face photos. It has no identity recognition and no quality scoring.
- Agent surface: `cui-studio.exe --headless-request request.json --headless-receipt receipt.json`, kinds `sort.open`, `sort.state`, `sort.items`, `sort.assign`, `sort.plan_apply`, `sort.apply`, `sort.verify`, `sort.export`, `sort.persons`, `sort.person_link`, and others. A tool's decision on a training bucket is only a suggestion until the operator confirms it.

</topic>

<topic id="overlap-and-division-of-labour" summary="What VoxVulgi should link to, and what it must own">

| Planned VoxVulgi capability | Facial | CUI Studio Sorter | Suggested owner |
|---|---|---|---|
| Sourcing jobs, queue, retries, bookkeeping | None | None | VoxVulgi |
| Tracked sources | Timeline source registry (read) and intake ledger; no downloader | None | VoxVulgi; propose to the timeline ledger where the source is a timeline source |
| Scraped images with provenance (URL, job, time) | None; free-text notes only | sha256 photo record, no URL | VoxVulgi |
| Subjects | Match People (in progress, fail-closed) | project = person | VoxVulgi keeps the sourcing subject and stores links to a Facial Person ID and a Workbench project |
| Event calendar / timeline | Timeline tab over canonical Obsidian stores | None | Existing canonical timeline stores; VoxVulgi links, does not create a third event store |
| Tags, notes | Yes, path-keyed, per workspace | Tags/notes on reference records | One owner per field; see risks |
| Results gallery | Strong: virtualised grid, viewer, search, contact sheets | Grid plus compare | Facial for browsing; VoxVulgi a light job-result view with an "open in Facial" intent (`media_tabs --action open --path DIR`) |
| Accept / reject sorting | Review queue, keep/review/cull, identity gate | Bucket sorting for training | Facial, then CUI Sorter; VoxVulgi none |
| Face identity, dedupe, quality | Yes | Face count only | Facial |
| Training export | Kohya export | Export to training | CUI Studio / Facial |

Risks when several apps touch the same files, with mitigations:

1. **Path-keyed Facial metadata is orphaned by any external rename or move.** VoxVulgi should treat downloaded files as immutable in place and record sha256 at download time. Any reorganisation after hand-off should go through Facial (`move_to`) or be followed by a fingerprint-proven rekey.
2. **Three bookkeeping stores for the same picture** (VoxVulgi provenance, Facial `.facial` DB, CUI `person-photos.jsonl`). Use sha256 as the only cross-app join key; store other apps' IDs as links, never as copies of their state.
3. **Copies with new names.** Facial copy-mode ingest and the CUI Sorter both copy and rename. Provenance must follow by sha256, not filename.
4. **Database lock.** A running Facial GUI owns the workspace database; a second process writing Media metadata gets an error receipt. VoxVulgi must not open `.facial/media/surrealdb` and should call `facial-cli` or intents only.
5. **State folders inside the scrape repo.** VoxVulgi scans, dedupe and cleanup must exclude `.facial/` and `.facial-media-retirement/`; the retirement folder is recovery data that Facial's own installer deliberately leaves alone.
6. **Scale.** The inspected task repo holds 2.4 M files. `identity_dedup` caps at 20k images; hand over per-subject or per-job subfolders, not the task root.
7. **Workspace switching.** `set_workspace_root` persists; an agent hand-off could move the operator's Facial session. Prefer the environment override; verify before relying on it.
8. **Maturity.** Facial is 0.1.11 and Match is fail-closed. Depend on the review queue, identity gate and Media intents; treat Person IDs as optional links until Match is released.
9. **Tool decisions are not operator truth** in either sorter (Facial `suggestion` state; CUI "suggestions to confirm"). VoxVulgi should store received decisions with their origin and state.

High-return additions while the area is open (proposals, not verified designs): a VoxVulgi-written per-job provenance manifest (sha256, source URL, subject, event ID, capture time) placed outside the image folders; a request to Facial for a provenance-manifest join at `review_init`, modelled on the existing `--gate-manifest` join; a single "send job folder to Facial review" action that runs steps 2-4 above and stores the returned session ID on the job.

</topic>
