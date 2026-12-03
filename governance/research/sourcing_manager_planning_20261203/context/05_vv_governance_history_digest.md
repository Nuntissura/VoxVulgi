---
file_id: sourcing-manager-planning-20261203-ctx-05-vv-governance-history-digest
file_kind: research_digest
updated_at: 2026-12-03
---

<topic id="method-and-limits" status="recorded" summary="How this digest was produced and what was not inspected">

Read-only inspection on 2026-12-03 (Grep and partial reads; no build, test, app launch or network). Paths are relative to the repo root. This digest is context, not authority.

NOT_INSPECTED: product source beyond a directory listing; proof bundles under `product/desktop/build_target/tool_artifacts/wp_runs/`; bodies of WP-0305, WP-0342, WP-0118..0123, WP-0226; `ROADMAP.md` beyond headings and three sections; `TECHNICAL_DESIGN.md` §5.1-5.5 and most of §5.6; `AGENTS.md` versus `CLAUDE.md` content parity (both 289 lines); `offline-installer-runtime/GUIDE.md`.

</topic>

<topic id="governance-layout-and-authority" status="recorded" summary="Where governance lives and which surfaces bind">

- `governance/README.md` is a 4-line index of `spec/`, `templates/`, `scripts/`, `workflow/`. Also present: `Audits/`, `release/` (`BUILD_CHANGELOG.md`, two offline-installer postmortems), `research/`, `snapshots/`.
- Authority surfaces at repo root: `CLAUDE.md`, `AGENTS.md`, `CODEX.md`, `PROJECT_CODEX.md`, `MODEL_BEHAVIOR.md`, `build_rules.md`.
- `governance/workflow/TASK_BOARD.md` states it is "the single source of truth for work status", rows are "append-only per WP; do not rewrite old Notes text", and the file is not machine-parsed (verified there 2026-09-23).
- Not found: an ID registry, repo-governance or product-code topology artifact, work-packet stubs, or an archive folder for superseded packets (SUPERSEDED packets stay in `work_packets/`). `governance/templates/WORK_PACKET_TEMPLATE.md` still describes the old single `.md` packet and is not what the newest packets use.

</topic>

<topic id="work-packet-conventions" status="recorded" summary="Packet, refinement, microtask and board-row format as practised in WP-0350..0355">

**Files** in `governance/workflow/work_packets/`: `WP-XXXX_<UPPER_SNAKE_TITLE>_v1.json` + `WP-XXXX_<TITLE>_v1_REFINEMENT.md` (WP-0350..0355; WP-0336..0347 used `_REFINEMENT.json`) + optional folder `WP-XXXX_<TITLE>_v1_microtasks/` holding `WP-XXXX_<TITLE>_v1_MT-NN_<NAME>.md` (only WP-0354 has one).

**Packet JSON top-level keys** (WP-0350..0355): `id`, `version`, `title`, `status`, `taskboard` (`"../TASK_BOARD.md"`), `refinement`, `acceptance` (array of sentences), `proof`, plus as needed `extends`, `research` (path to a `governance/research/` note), `operator_request` (dated quotes), `decision_record`, `decisions` (objects: `id` like `D-2026-11-27-sign-in-window-only`, `date`, `operator_quotes` verbatim, `interpretation`, `decision`, `supersedes`, `spec`, `unverified`), `microtasks`, `verified_scope`, `remaining_scope`, `verification_pending`, `files`, `files_removed`, `build_sha256`. Some Codex packets (WP-0345) add `file_id`, `file_kind`, `updated_at`, `proof_summary`.

**Microtasks** are objects in the packet's `microtasks` array: `id` (`WP-0354-MT-01`), `title`, `status`, optional `proof`, `blocks`, `progress`. Microtask status is free text (`PENDING`, `IN_PROGRESS`, `DONE`, or a long descriptive token naming exactly what is and is not proven). Microtask files use frontmatter `file_kind: microtask_plan` and topic tags.

**Refinement** (`.md`): YAML frontmatter (`file_id`, `file_kind: refinement`, `updated_at`) then flat topic blocks carrying `id` and `wp` attributes. WP-0350 and WP-0354 both carry `scope`, `research` and `red-team`; WP-0354 adds `current-state`, `nas-library` (invariants every microtask must keep) and `open-decisions`. Research topic lists sources checked, patterns, reuse, rejected options, selected approach, validation plan, and marks unread external sources `UNVERIFIED`. Red-team is a table: Risk | Failure scenario | Minimum control, with controls tied to microtasks.

**Board row**: `| WP-XXXX | Title | STATUS | Owner | dated notes … [Contract](work_packets/….json) · Proof: \`product/desktop/build_target/tool_artifacts/wp_runs/WP-XXXX/summary.md\` |`. Newest rows (WP-0326..0333, WP-0350..0355) are appended at the file end (line 418-423); a newest-first block for WP-0334..0348 sits at the top; the main ascending table starts at line 73.

**Status vocabulary** (board legend): `BACKLOG`, `IN_PROGRESS`, `BLOCKED`, `DONE`, `SUPERSEDED`, `NEEDS_VALIDATION` (implemented, exact remaining proof named), `REVIEW`.

**Next free WP number: WP-0356.** Highest packet file, board row and git-log mention is WP-0355. WP-0349 has no file and no board row; it is cited once (WP-0350 refinement, "prior WP-0349 benchmark").

**Spec anchoring**: rules get stable IDs `[VV-<wp>-<AREA>-NNN]` (`VV-0341-UX-001`, `VV-0355-POLICY-003`, `VV-0355-TD-014`). New sections are added as `## Title (WP-XXXX)` at the top or bottom of the spec. Superseded text stays inline, marked "(superseded by <ID>, <date>)"; retired IDs are kept.

</topic>

<topic id="proof-and-build-rules" status="recorded" summary="PROOF_STANDARD.md and build_rules.md, read fully">

`governance/workflow/PROOF_STANDARD.md` (Active, 2026-03-08):

- `DONE` needs: shipped behaviour matches scope and acceptance; proof bundle under `product/desktop/build_target/tool_artifacts/wp_runs/<WP-ID>/...` with mandatory `summary.md` (template `governance/templates/PROOF_SUMMARY_TEMPLATE.md`: Outcome, Verification, Evidence, Notes) and exact commands or scenarios (or `evidence.json`); automated checks green on the final state; manual or operator verification when build or unit checks cannot credibly verify.
- Four classes: governance-only, code-only, app-boundary (at least one bridge/Tauri/installer path), manual/UI-heavy (exact operator flow plus screenshots). Build-only proof is insufficient for workflow-risk packets.
- §8: a packet that cannot meet the standard stays `BACKLOG`, `IN_PROGRESS` or `BLOCKED`, never optimistic `DONE`.

`build_rules.md` (2026-05-12):

- Every build or UI-impacting change is verified through the real app boundary: visual inspection plus navigation/interaction evidence, without popping the window or taking keyboard/mouse.
- `VV-BUILD-AGENT-001..006`: computer-use is not a routine path (needing it means the agent surface is incomplete); every operator workflow needed for proof must be reachable through the semantic agent surface with the same product behaviour; controls declare stable identity, permitted action, effect class, availability; actions are bounded, attributable and return a structured receipt; destructive or credential behaviour is not made agent-operable for test coverage; token from the PID-bound sidecar.
- Offline payload: `-CoreOnly` builds never touch the payload; compile cache is `product/desktop/build_target/cargo_cache`; installer rules live solely in `offline-installer-runtime/GUIDE.md`.
- `VV-BUILD-VERSION-001..004`: no build, repair, retry, test or packaging command writes a version; version files and `BUILD_CHANGELOG.md` stay byte-identical.
- "No More Cards": no new card UI or generic bordered boxes; use header strips, stepper rows, master-detail panes, tables, lists, toolbars, drawers, accordions, status strips, focused modals; reduce cards when touching a card-heavy surface.

</topic>

<topic id="spec-anchors" status="recorded" summary="Section numbers in PRODUCT_SPEC.md (PS) and TECHNICAL_DESIGN.md (TD) that new work can anchor to">

- **Media Library / gallery**: PS §4.1 (lines 196-215 list/filters; `VV-0341-SEARCH-001`, `VV-0341-LISTS-001`, `VV-0341-DELETE-001`), PS §8.0.1, PS §8.2 (lines 669-675: canonical name "Media Library"; tabs All/Videos/Images/Audio/Favorites; list-first with optional bounded grid; detail drawer; saved views; "browsing does not probe storage"). TD §3 (canonical projection, `filtered_total`), TD §6.6 (favorites table, substring search, keyset pagination, virtualized renderers). The word "gallery" does not occur in either spec.
- **Image Archive**: PS §4.1 (`VV-0341-IMAGE-001` recurring web/Pinterest sources; lines 158-165 batch crawl, manifest), PS §8.0.1. TD §4 (`image_archive` track), TD §5.6 (`VV-0341-RECURRING-001` dedicated image-source table, `VV-0341-IDENTITY-001` physical-path owner and shared identity for images). Image Archiver keeps its own request cookie (`VV-0355-POLICY-003`, `VV-0355-TD-014`).
- **Instagram / TikTok**: PS §4.1 (lines 98, 155-157), PS §8.2 (lines 666-668), PS top section "Sign-in through the in-app sign-in window only (WP-0355)"; TD §5.6, TD §6.6 (provider adapter contract, Instaloader option, TikTok IDs), `VV-0320-POLICY-001` pacing lanes.
- **Tags**: PS §4.1 "Smart tags v1", PS §6 "Smart tags v2" (named entities people/places/orgs), search over tags (PS §8.2). TD §3 names `tag`/`library_item_tag` and `smart_tag`/`library_item_smart_tag`. Implementation state NOT_INSPECTED.
- **Notes**: only PS §8 Item detail "tags + notes". No notes table in TD §3.
- **Collections**: PS §4.1 "collections/playlists" and container semantics; TD §3 says normalized `library_container` tables do not exist yet; grouping comes from `media_source_membership`.
- **People/artists**: none as an entity; only uploader/channel provider metadata (PS §8.2 line 660) and Smart tags v2.
- **Calendar/schedule/timeline**: none for media. Only refresh intervals, PS §6 "scheduled tasks", subtitle timeline, ROI-16 artifacts timeline.
- **Agent bridge**: PS §4.1 "Built-in headless UI audit", PS "WP-0317 user manual and quiet agent operation"; TD §6.5, "WP-0317 quiet agent controls" (`product/desktop/src/lib/agentManual.json` feeds Options manual and `/agent/manual`).
- **Database (SurrealDB)**: TD §1 (SurrealDB 4.0.1, pinned external server the app owns, `surrealkv` store), TD §2 (lines 78-94 runtime, startup and shutdown order), TD §3 "Data Model (SurrealDB)": 74 schemaless tables at data-model version 68, 36 indexes, native bootstrap; "The SurrealDB runtime has no numbered schema migrations".
- **Concurrency**: TD §4 (six durable tracks, provider gates), PS §4.1 "Download execution tracks", PS §7.
- **Crates/modularity**: only TD §5.6 `VV-0341-QUERY-001` (`voxvulgi_library_query` crate) and `VV-0341-MODULE-001`. No crate map in the spec.

</topic>

<topic id="history-ports-disk-nas" status="recorded" summary="Past failures: port exhaustion, disk read storms, NAS probing">

**Port exhaustion — WP-0345 (DONE).** Problem: YouTube helper unusable; Winsock 10048 with 15,825 TIME_WAIT sockets on the provider port out of 16,384 ephemeral ports. Root cause: `jobs.rs` checked runtime status inside queued-candidate loops and `tools.rs` created a new HTTP agent per ping, then checked health again before start. Fix: one reused loopback connection pool per managed child, coalesced passive probes, bounded automatic starts. Rejected: widening the Windows TCP range. Lesson: never open a connection per row, per candidate or per poll; the app now talks to SurrealDB over loopback HTTP too (TD §2), so the same rule applies to any new per-item query pattern (client pooling in the SurrealDB path NOT_INSPECTED).

**Disk read storms — WP-0324, WP-0321 S3, WP-0335, VV-FREEZE-002/012.** Problem: 148.9 GB logical reads by `desktop.exe`; 7-minute startups. Root causes: provider install status re-hashed an 88.5 MB `node.exe` plus npm files and spawned `node/npm --version` on every call, once per queued candidate; startup re-hashed the runtime every launch; over 8,000 forced-fresh helper identity computations; a synchronous 512 MiB thumbnail-cache eviction ran inside download finalization and parked workers before library publication. Fixes: size+mtime stamps with a 10-minute full re-hash and single-flight (6 polls: 662.7 MB / up to 42.6 s became 131.4 MB / 24-31 ms); receipt-based startup verification (7 min to 4 s); asynchronous coalesced thumbnail cleanup. Lesson: cache identity by stamp, single-flight expensive checks, keep housekeeping off the job critical path.

**NAS probing — WP-0253, WP-0274, WP-0320, WP-0325, WP-0354 `nas-library`.** Problem: singles "start then disappear"; panels stall. Root cause: a 300 ms write-time alias probe against a NAS that answers in up to 3.5 s produced a permanent false failure; a subscription list did 255 per-row stats. Fixes and standing bounds: root existence 700 ms; media probe pool 4 workers, queue 64, 1.5 s; alias probe 300 ms read, 3 s write; transient storage errors requeue; availability is a cached observation (`present/missing/unreachable/slow`); deletion refused when storage is Unreachable or Slow. Rules: lists must not start a full NAS scan or generate every thumbnail (`VV-0341-LISTS-001`); opening a pane must not probe every media path (TD §6.6). Stored paths are absolute strings and are never rewritten; root moves go through `config/root_aliases.json`. Open defects carried in WP-0354: library transfer selects 0 items because media paths are UNC while the root is `Z:`; `\\?\UNC` matching unverified.

</topic>

<topic id="history-polling-database-freezes" status="recorded" summary="Past failures: polling storms, database contention, freezes">

**Polling storms — WP-0127, WP-0241, WP-0243, WP-0245, WP-0274, WP-0311.** Root causes found: seven parallel `jobs_list` intervals in one page; a hidden pre-mounted Diagnostics page running heavy probes; a global Instagram heartbeat firing on every page; N+1 hydration (one freeze trace held 1,071 `command_slow` rows, 672 `library_get` and 227 `item_outputs`). Fixes: shared visibility-aware non-overlapping loops, lightweight snapshots, batched hydration, single-flight by semantic key (at most four Diagnostics operations). Lesson: one poll loop per surface, gated on visibility, reading an indexed rollup (TD §6.6), never deriving from full history.

**Database contention — WP-0223, WP-0243, WP-0244, WP-0312, WP-0323, WP-0333, WP-0338, WP-0347, VV-FREEZE-003/004/005/011/013/015.** Problem: "database is locked", reads of 11.8 s, nine `writer_admission_timeout` events, one writer held 14.6 s. Root causes: all lanes shared one FIFO writer and four readers; size-sensitive scans (51 MB read for one identity miss); per-item writes (468 links took 280 s); job history of 339,510 rows; small synchronous WAL writes accumulating seconds on a saturated local disk (the lower-layer cause stayed unresolved). Fixes: bounded grouped transactions (468 links in 1.6-2.5 s), materialize-then-release reads, covering indexes, purge to 17,649 rows (library count 152 s to 1 s). Rule kept after SQLite removal: `VV-DBRUNTIME-003` — filesystem, NAS, network, hashing and child-process work stays outside the write lock and transactions. Lesson: lane budgets do not isolate shared resources.

**Freezes — WP-0067, WP-0103, WP-0221, WP-0242, WP-0250, WP-0278, WP-0298 (BLOCKED), WP-0314 (BLOCKED).** Several distinct causes: WebView2 occlusion throttling (fixed by browser switches), a 115 s synchronous command handler, command and probe pressure. WP-0298 recorded 127/127 native-window not-responding with 127/127 healthy bridge probes and no single proven causal chain. Lesson: commands must be async with bounded blocking workers (`VV-0341-SHELL-001`); use the freeze report and `vvwatch.cmd`; do not claim a cause from elapsed time alone.

</topic>

<topic id="history-lanes-providers-proof-modularity" status="recorded" summary="Past failures: concurrency, bot blocking and sign-in, proof discipline, modularity">

**Concurrency limits — WP-0254, WP-0274, WP-0320, WP-0321 S4, WP-0334.** Problem: "vv can't do 2 things at once". Root cause: one global FIFO pool; a playlist refresh fanned about 1,000 child downloads into it. Fix: durable tracks `youtube_single`, `youtube_recurring`, `instagram`, `other_video`, `image_archive`, `localization` with per-track budgets plus shared provider gates. Carried defect (WP-0353): migrated track limits allow 12 concurrent YouTube downloads. Lesson: a new job kind needs its own track or an explicit place in an existing one, and a provider gate.

**Rate limits, bot blocking, sign-in — WP-0257, WP-0263 (BLOCKED), WP-0191, WP-0303, WP-0304, WP-0319 (BLOCKED), WP-0320, WP-0339, WP-0355 (IN_PROGRESS).** Root cause of the worst incident: a burst of 255 channel enumerations tripped YouTube anti-bot and one cookie rejection became a global sticky block (276 refreshes failed). Current rules: two modes `normal`/`cooldown`; one classified block enters cooldown per sign-in identity, 1 h doubling to 6 h, one canary; "Update all" trickles (25 most-overdue); Instagram and TikTok 429/IP block holds the whole provider 1 h to 24 h (WP-0354 `decision_record`); YouTube thresholds must not be copied to other providers without evidence (PS §8.2). Instagram remains fragile: `feedback_required`, anonymous access exposes only page one. Since 2026-11-27 the in-app sign-in window is the only sign-in, one saved session per service, no per-job or per-subscription cookies; no cookie value in any log, trace or error. Lesson: scraping must be passive, paced per provider, and must surface a hold reason and next attempt time instead of retry loops.

**Attestation, receipts, proof — WP-0313, WP-0316, WP-0326, WP-0330, `governance/release/OFFLINE_INSTALLER_RELEASE_FAILURE_POSTMORTEM_2026-08-30.md`.** Postmortem root causes: packaging conflated with recertification; a self-contradicting guide followed; version bumps tied to builds; broad reruns used to find narrow defects; dependency truth duplicated across files. WP-0326 reconciled 64 stale open rows and corrected 40 statuses. Lessons: one authority per procedure; exact-case proof (`VV-SOT-007`); proofs run on isolated profile copies, never the installed profile; say "built, not installed" when true.

**Modularity and crates — WP-0119, WP-0128, WP-0301, WP-0341, WP-0354 MT-03..05.** WP-0119 found monolithic operator/runtime modules, an oversized Tauri command hub and inline Python. WP-0341 acceptance required "smaller Rust crates [that] follow verified responsibility/dependency boundaries" and produced `product/library-query` (`voxvulgi_library_query`). Crates today: `product/engine`, `product/desktop/src-tauri`, `product/library-query`; no `[workspace]` table was found in those three manifests. WP-0354 planned its extraction from a static scan (`jobs` items are used by 39 engine and 8 desktop `surreal_*` files, 251 distinct items), rejected "delete first, fix compile errors afterwards", and chose additive first, destructive last, gated by a path-identity comparator on a profile copy and a checkpoint commit before large refactors. External guidance on splitting a Rust crate was listed `UNVERIFIED` there. Lesson: split behind a behavioural equivalence gate, move bounded pools and receipts with the code that owns them.

**Image archive and library lineage.** WP-0015 (crawler), WP-0106 (Pinterest), WP-0061 (thumbnail cache, virtualization), WP-0100/0136/0170 (library UX, list mode, search), WP-0220 (multi-library), WP-0268/0275/0276/0286 (canonical identity, membership, unification), WP-0305 (tabs, favorites, saved views, drawer), WP-0341 (recurring image sources, complete lists), WP-0342 (Media Library overhaul), WP-0351 (Image Archiver worker proven on SurrealDB; "image partial banner totals across restart" open).

</topic>

<topic id="research-lessons" status="recorded" summary="Durable lessons from the two research notes">

`governance/research/2026-10-20_download_freeze_causes.md` (fifteen findings VV-FREEZE-001..015): helper readiness clock excluded preparation and discarded the failure reason; one serialized helper lifecycle coupled singles and subscriptions; local database waits of 11-19 s were real and intermittent; lanes shared one writer, four readers and one dispatch loop; an explicit destination could reach unbounded filesystem calls; finalization blocked in thumbnail eviction; `npm --version` probe failures were collapsed to `None`. Host evidence: C: queue length 33-57 with 62-116 ms writes, UDP and TCP port exhaustion events the same day; the device/filter cause was never identified. Six repairs followed (helper-version reuse, warm database path, independent lane dispatch, bounded identity lookup, async thumbnail cleanup, durable waiting at the configured destination with no silent local fallback). Operator requirements preserved there: singles stay usable while subscriptions run; multiple libraries including NAS; keep the configured destination through outages.

`governance/research/2026-11-11_database_choice_review.md`: recommended keeping SQLite and trialling SurrealDB only if a database bottleneck recurred (SQLite writes take turns; SurrealDB allows overlapping writes; embedded SurrealDB allows one process, so the watchdog loses direct inspection). Sequence after it: WP-0315 `reject` (2026-09-23) → WP-0350 copy trial (SurrealDB 4.0.1, SurrealKV, private authenticated loopback server) → WP-0351..0353 → live profile on SurrealDB 2026-11-23 (74 tables, 3,171,333 rows) → operator 2026-11-24 "transfer everything to surealdb so we can remove sqlite from this repo" → WP-0354. Current runtime (TD §2): 20 s request timeout, 32 MiB response limit, one in-process write lock, transaction conflicts returned as errors. Known open items: SurrealKV commits can stall past 20 s; root-rebind holds the write lock about one minute at 27k jobs; search is regex scans with no full-text index.

</topic>

<topic id="audits-and-keyword-search" status="recorded" summary="governance/Audits contents and mentions of the new feature's vocabulary">

`governance/Audits/` holds only two 4K Video Downloader+ audits dated 2026-02-28 (`…CRASH_DEBUG_AUDIT…`, `…TECHNICAL_FEATURE_AUDIT_AND_PORTING_NOTES…`: feature inventory and reliability lessons for the port; advises keeping provider parsing separate from UI wiring and treating parse failures as expected) plus `4KVDP_exports_2026-02-28/`. No UI/UX, Media Library or architecture audit file exists there. Audit work lives in packets: WP-0118..0123 (repo audit programme), WP-0121 (contention), WP-0226 (read-only UI read sweep); bodies NOT_INSPECTED.

Keyword search across `governance/**/*.{md,json}`:

- "image sourcing", "scrape job", "idol", "calendar", "Facial", "CUI Studio": no occurrence as a feature or sibling app.
- "LoRA": `workflow/OVERNIGHT_2026-07-01_SUMMARY.md` (LoRA runs named as competing machine load) and WP-0248 (a cookie file path under `D:\Projects\Image_sourcing\lora_avatar_test_0007\`).
- "Kpop": WP-0220 (the NAS library holds Kpop/Porn legacy archives) and WP-0282 (a channel name).
- "image source": the existing recurring Image Archive sources (PS `VV-0341-LISTS-001`, WP-0341, WP-0354).

The feature is new ground for this repo's governance: no subject, event, timeline or sourcing-job entity exists in the specs.

</topic>

<topic id="planning-constraints" status="recorded" summary="Version, build and structural rules the plan must not violate, and gaps to resolve first">

- Version is 0.2.1 (`product/desktop/src-tauri/tauri.conf.json`, `product/desktop/package.json`), assigned by the operator 2026-11-25; `BUILD_CHANGELOG.md` ends at 0.1.206. Builds keep the assigned version; a changelog entry follows only an operator-designated, proven release (`VV-CODEX-VERSION-001..003`).
- Build with `governance/scripts/build_desktop_target.ps1 -CoreOnly -ExpectedVersion <version>`; one build flavour (SurrealDB), no feature flag; logs `product/desktop/build_target/logs`, outputs `…/Current`, archives `…/old_versions`; managed names without spaces.
- `VV-STARTUP-001..004`: database readiness precedes bridge, runners and every background component.
- `VV-AGENT-TEAM-001`: use subagents with distinct responsibilities. `VV-VALIDATION-SCOPE-001/002`: validate only what the task touches.
- User data: subscription lists, playlists and library metadata are irreplaceable; no deletion or rewrite; proofs never write inside an existing library folder.
- MKV-only rule covers new video outputs; images prefer JPEG defaults (PS §4.1).
- Gaps a plan should settle before a contract: (1) the SurrealDB runtime has no numbered migrations, so adding tables to existing stores needs a defined upgrade path; (2) WP-0351..0355 are all `IN_PROGRESS` (WP-0354 MT-06..08 pending), so new work stacks on an unfinished migration; (3) no stub, registry or topology convention exists here, so introducing one is a governance decision for the operator; (4) every new workflow needs agent-bridge coverage and a manual entry (`VV-BUILD-AGENT-002`, `VV-AGENT-MANUAL-001`).

</topic>
