---
file_id: sourcing-manager-planning-20261203-round-1-architecture-delivery
file_kind: research_report
updated_at: 2026-12-03
role: modular-architecture and delivery planner
round: 1
---

<topic id="recommendations" summary="Nine recommendations, each with why, reuse, risk and proof">

# Recommendations

Crate prefix `voxvulgi_` matches the existing crates. Only two crates carry the working word `sourcing`; the rest are named by concept, so the R15 name decision renames two folders at most.

| # | What | Why | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| A1 | Virtual workspace at `product/Cargo.toml`, flat `product/crates/*`, the three existing crates listed under `exclude` for now | Field standard for 10k–1M lines; root file sits in its final place; existing lockfiles and build script untouched | `product/library-query` precedent (WP-0341) | Inheritance for path dependencies used from outside the workspace is UNVERIFIED → first microtask checks it; fallback is explicit versions | Lockfile diff shows only new local packages; governed `-CoreOnly` build green |
| A2 | Store **port** crate (`voxvulgi_store_api`, a trait) implemented by the engine for `SurrealTrial` | New crates never depend on the 124k-line engine or its whisper C++ build; `query` stays crate-private | `SurrealTrial` client, writer mutex, conflict string | Port leaks raw SQL everywhere → table-ownership rule (below) | Crate tests against a fake store; headless write-then-independent-read on an isolated profile |
| A3 | One command registry shared by the agent bridge and one generic Tauri command | UI and agents run the same function (`VV-BUILD-AGENT-002`); `generate_handler!` grows by one line, ever | Dotted-command receipts, `/agent/capabilities` | Loses per-command Tauri permissions → stays inside the existing `main`-window gate | Capabilities lists the family; same command via bridge and via UI audit action gives the same row |
| A4 | One external job executor seam in the engine queue | Feature jobs get claim nonce, cancel, retry ladder, pause, logs and the Jobs page without touching `jobs.rs` bodies | `SurrealTrialWorkers`, `RetryKind`, tracks | New lane = one more 1 s polling loop → exactly one lane for all feature job kinds | Headless: enqueue, cancel, retry of a no-op job kind; `/agent/jobs_tracks` shows the track |
| A5 | Feature crates split by dependency weight and reuse, bundled by one host crate | "Small crates, bundled" (R18) with a wide, shallow graph | Asset-repo "module asset" pattern | Too many crates → cap at 15, size rule below | `cargo test -p <crate>` per crate, seconds not minutes |
| A6 | Frontend `features/` + `shared/` folders; new page is never a `LibraryPage` mode | Stops the 6,365-line component growing | `VirtualCollection`, `usePagedRows`, `data-agent-*` contract | Import rules rot → one contract test in the existing `node --test` suite | Test fails on a cross-feature import |
| A7 | Tags and notes keyed by a generic target reference; library items first | R9 extension to videos, Instagram, TikTok becomes a one-line mount | Existing `tag`, `library_item_tag` tables already read by search | Table shapes NOT_INSPECTED → settle in refinement | Tag an image and a video through the same command |
| A8 | Shared contracts (handoff manifest, content identity, tag vocabulary) come from the asset repository; storage and UI stay per app | Three apps join by sha256 only | `hsscrap`, `handshake_canonical_json` candidates | Asset is heavier than needed → evaluate before contract, do not copy | Asset's own tests + VV round-trip |
| A9 | Sequence: seams → visible bookkeeping → acquisition → migration → library revamp; no existing code moves until WP-0354 closes | Split and feature never touch the same lines | — | See risks topic | — |

</topic>

<topic id="crate-layout" summary="Proposed tree, layers and rules">

# Crate layout

```text
product/
  Cargo.toml                      virtual manifest: members = ["crates/*"], exclude existing three, resolver set
  engine/  library-query/  desktop/src-tauri/        unchanged for now
  crates/
    voxvulgi_kernel/              L0  ids, date precision, age-at-date, TargetRef, actor/operation stamp, errors
    voxvulgi_store_api/           L1  Store trait, StoreError (Conflict/Timeout/...), chunked-write and conflict-retry helpers
    voxvulgi_command_api/         L1  command descriptor (name, read_only, effect, schema), dispatcher, gate class
    voxvulgi_subjects/            L2  subject profile: names, aliases, wrong-identity tokens, birth date
    voxvulgi_calendar/            L2  past and planned events, date precision, locations
    voxvulgi_annotations/         L2  tags, notes on any TargetRef
    voxvulgi_sources/             L2  source registry, site rules as data, yield/saturation/block state
    voxvulgi_captures/            L2  capture record (item ↔ subject/event/source), opaque naming, content identity
    voxvulgi_coverage/            L2  event × source matrix, depth checklist, "not yet dug" answers
    voxvulgi_pacing/              L2  per-host/per-account budgets, backoff, breaker, hold reasons (pure state + clock port)
    voxvulgi_frames/              L2  frame-sampling plan, sharpness and perceptual-hash scoring (CPU only)
    voxvulgi_handoff/             L2  neutral manifest out, decisions in
    voxvulgi_acquire/             L3  primitives: fetch, extract, resolve-original, probe, download, gate, dedupe, import
    voxvulgi_sourcing_commands/   L4  registers every command family, maps input to L2/L3 calls
    voxvulgi_sourcing_host/       L5  the bundle: only crate that depends on the engine; implements ports, job executor
```

Rules (dependency direction is downward only):

- L0–L4 never depend on `voxvulgi_engine`, `tauri`, `ureq`, ffmpeg or the filesystem directly. Network, clock, ffmpeg, library registration and the store are traits ("ports"); `voxvulgi_sourcing_host` implements them with engine functions. This is the shape Fast Rust Builds recommends: a vocabulary crate, independent features, one leaf that ties them together.
- L2 crates do not depend on each other except `coverage` → `calendar`, `sources`, `captures`. Cross-links are ids from `kernel`.
- Table ownership: a crate reads and writes only tables it defines in its own `schema.rs` (`DEFINE TABLE/INDEX IF NOT EXISTS`, the existing post-v68 pattern; never the contract-checked `TABLES[74]`). Writing another owner's table goes through that owner's API.
- Crate boundaries use `&dyn Trait` and concrete types, not generics. No `build.rs`, no proc-macro crates in `crates/`. Whisper's C++ build stays in the engine only.
- `[workspace.dependencies]` pins serde, serde_json, uuid, sha2, thiserror at the versions the engine already resolves. `[workspace.lints]`: `unsafe_code = "forbid"`; each crate opts in with `[lints] workspace = true` (inheritance is not automatic).
- Size rule (project convention; no numeric field standard found, UNVERIFIED as "best practice"): split a crate at about 5,000 lines or when it gains a heavy dependency, a second consumer, or a different change rhythm; files at about 800 lines. rust-analyzer's 32 crates is the reference scale.
- A zero-cargo check (script or node test reading `crates/*/Cargo.toml`) fails if any crate other than `*_host` names the engine or tauri.
- Later unification (own packet, after WP-0354): move the three old crates from `exclude` to `members`, listing `desktop/src-tauri` explicitly (a 2021 Tauri CLI issue mis-detected glob members; current status UNVERIFIED) and keeping the explicit `CARGO_TARGET_DIR` the build script already sets. Gate: `cargo tree` before/after diff.

</topic>

<topic id="first-seams" summary="Store port, job executor, command registry, manual">

# The seams needed first

**Store port (minimum change).** Add `impl voxvulgi_store_api::Store for SurrealTrial` in one new engine file (about 60 lines, delegating to the existing private `query`). Nothing else in the engine changes; `query` stays `pub(crate)`. Rejected: making `query` public (every new crate would depend on the whole engine); moving `SurrealTrial` into a lower crate (about 45 engine files hold `impl SurrealTrial` blocks, and Rust allows inherent impls only in the defining crate). Port surface: `read`, `write` (sent once, as today), `transact`, `ensure_schema`, plus helpers `retry_on_conflict` and `write_chunked` (bounded grouped transactions). Risk: a second uncontrolled SQL surface → ownership rule above, typed `StoreError::Conflict`, and no filesystem or network inside a write (`VV-DBRUNTIME-003`).

**Job queue.** One new job type with an `executor_kind` string and JSON parameters, one new lane, registered executors passed to `start_desktop`. Network work and local CPU work get separate budgets under that one lane (whether one claim can serve two budgets is UNVERIFIED until the refinement reads `Lane::claim`). Per-host pacing lives in `voxvulgi_pacing`, not in the queue.

**Bridge and Tauri.** `bridge_command` gets one fall-through to the registry; `/agent/capabilities` merges registered names. A third gate class, "bookkeeping write", is allowed without queue workers (today's queue-write gate would hide it in Safe Mode) but still obeys the live-actions switch, token, `actor_id` and `operation_id`, and uses the existing dotted-command receipt wrapper so every write is idempotent and attributed. One async Tauri command `vv_command(name, input)` in a new small file runs the same dispatcher on a blocking worker. A Tauri plugin crate was considered and set aside for the first cut: it needs permission files and a second definition per command beside the bridge arm.

**Manual.** A fragment file beside `agentManual.json`, merged by `agent_control.rs` and `AgentManual.tsx` (about ten lines each). A test asserts registry descriptors equal manual entries.

Edit budget per packet in the giant files (`lib.rs`, `surreal_desktop_mode.rs`, `jobs.rs`, `App.tsx`, `LibraryPage.tsx`): additive only, about 30 lines each.

</topic>

<topic id="strangler-later" summary="Natural first extractions from the engine, when next touched">

# Strangler path (later, not now)

1. Naming and path helpers (three copies of `sanitize_folder_map`, private sanitizers in `jobs.rs` and `image_batch.rs`) → `voxvulgi_naming`. Pure functions, lowest risk.
2. `image_batch.rs` crawler (2,365 lines, already behind the `ImageAcquisition` trait) → `voxvulgi_acquire`, once the new primitives cover it.
3. Process runner (`cmd.rs`) and `ffmpeg.rs` → a process crate.
4. Provider retry rules and protection state machines (pure logic).
5. The store client itself, then `jobs.rs` and `tools.rs` last, each behind WP-0354's equivalence-gate method (additive first, destructive last, checkpoint commit).

</topic>

<topic id="frontend" summary="Feature folders, shared primitives, splitting the big component">

# Frontend modularity

```text
src/shared/ui/      MediaGrid, Lightbox, TagChips, TagEditor, NoteEditor, DateRange, Timeline, StatusStrip
src/shared/api/     command.ts (one invoke wrapper), types generated from command schemas
src/shared/agent/   helpers that stamp data-agent-action-id / effect-class
src/features/subjects | calendar | sources | captures | annotations | handoff
src/pages/<Feature>Page.tsx   lanes inside one page (navigation is full at nine buttons)
```

Rule: `shared → features → pages → app`; features never import each other; composition happens in the page (Feature-Sliced Design and bulletproof-react agree). No barrel files (Vite tree-shaking cost). Enforcement by a contract test now; dependency-cruiser or ESLint zones later if rules grow (no ESLint exists in the repo today).

Splitting `LibraryPage` safely, given 19 tests read it as text:

1. Step 0, no behaviour change: the 19 tests read through a helper `readSourceSet("media-library")` whose list is `[LibraryPage.tsx]`. Tests stay green.
2. Build gallery primitives in `shared/ui` and prove them in the new feature's captures lane (new code, no legacy tests).
3. Mount a new `MediaLibraryPage` for `mode="media_library"`; extend the source-set list as code moves; delete the dead branches last.
4. Archiver modes follow the same pattern one at a time.

</topic>

<topic id="tags-notes-and-sharing" summary="Placement for cheap extension; what to share with Facial and CUI Studio">

# Tags, notes and sibling sharing

**Placement (R9).** `voxvulgi_annotations` stores `(TargetRef{kind,id}, tag|note, actor, time)`. Acquired images are canonical library items, so tagging a library item already covers videos, Instagram and TikTok items; `kind` also allows subject, event and source. Prefer writing the existing `tag`/`library_item_tag` tables (search already matches tags) with side tables for namespace, colour and notes; shape check in refinement. UI components take a `targetRef` prop, so adding tags to another archiver is a mount, not a build.

**Asset repository.** Found a local clone at `D:\Projects\LLM projects\.assets\assets` (remote `Nuntissura/assets`, branch `codex/handpick`, local head `3b70ad89`, catalog 1.1.0 dated 2026-10-22). Read-only, not fetched, so freshness is NOT verified. Relevant entries:

| Asset | What it offers | Fit |
|---|---|---|
| `hsscrap` | capture provenance, media-item identity, URL normalisation, origin-preserving tag assignment plans, gallery reconciliation, transfer projections with canonical hashes; separate egui metadata/tag inspector | Strong candidate for capture and handoff contracts; its manual says host adoption is incomplete; heavier (access partitions, revision fences) |
| `rss` | source subscriptions, bounded resumable acquisition, checkpoints | Candidate for source registry contracts |
| `Ferric_Forager` | discovery, acquisition, ffmpeg, net, storage crates | Inspect before writing `voxvulgi_acquire` |
| `handshake_canonical_json` | canonical JSON + SHA-256 | Use for manifest hashing |
| `handshake_ckc_provenance` | provenance identity types | Inspect |

Not found: gallery, lightbox, calendar or React tag/note components. Policy requires a proper discovery run (with fetch) before contracts are final; that run was out of bounds here.

**Share versus keep.** Shared libraries: handoff manifest format, content identity (sha256; perceptual-hash algorithm and version), tag vocabulary and normalisation, opaque-name rule. Per app: storage, job queue, bridge, all UI (egui in Facial, React in VoxVulgi). Facial needs one small change later: accept a provenance manifest at review start, modelled on its existing gate-manifest join.

</topic>

<topic id="delivery-plan" summary="Work packets in order, with size, dependency and proof">

# Delivery plan

Each packet: JSON contract + refinement (scope, research, red-team), proof bundle with `summary.md`, manual entries and agent declarations included in the same packet. Standard proof = `--agent-headless` on an isolated base directory: capabilities → command with `operation_id` → independent read of canonical rows → navigate, `ui_audit`, snapshot, dump.

| WP | Title | Operator sees | Needs | Size | Extra proof |
|---|---|---|---|---|---|
| 0356 | Spec, crate map, gallery-first spec change, asset discovery | Illustrated plan page | decisions below | S | governance-only |
| 0357 | Seams: workspace, store port, registry, executor, empty page, manual stub | New page with lanes, empty | 0356 | M | lockfile diff; startup-order tests (`VV-STARTUP-004`) |
| 0358 | Subjects | A subject page (names, birth date) | 0357 | S | — |
| 0359 | Calendar: past and planned events | Timeline for one subject | 0358 | M | bulk upsert of 500 events in bounded transactions |
| 0360 | Gallery primitives + captures lane | Real grid, lightbox, next/previous | 0357, spec | M | snapshot fidelity check of image grid |
| 0361 | Tags and notes | Tag and note under an image and a video | 0360 | M | same command on two target kinds |
| 0362 | Sources and coverage | Events × sources grid with gaps | 0359 | M | — |
| 0363 | Pacing and hold reasons | "Held until 14:20, host limit" strip | 0357 | M | local fixture server returning 429 |
| 0364 | Acquire I: fetch, extract, resolve-original (rules as data) | Candidate list per source | 0362, 0363 | M | fixture server only |
| 0365 | Acquire II: download, gate, dedupe, import, opaque naming | Images appear linked to event | 0364, 0360 | L | files carry no subject/source text; link read from store |
| 0366 | Search and social adapters over existing archivers | One query → candidates | 0364 | L | one bounded live canary |
| 0367 | Frames from library videos (CPU) | Frames in gallery with timestamp link | 0365 | M | GPU idle; per-video cap held |
| 0368 | Handoff to Facial and decisions back | "Sent 412, 380 kept" | 0365 | M | manifest hash verified by reader |
| 0369 | Migrate old job folders (dry-run first) | Old job visible as captures | 0365 | L | subset copy; no file moved |
| 0370 | Media Library on the new gallery; split `LibraryPage` | New main library | 0360, 0361 | L | 19 retargeted tests green |

Decide before 0356 starts: feature name (two crate names); who owns events (VoxVulgi store versus linking the existing timeline stores Facial reads); list-first → gallery-first spec change; table upgrade rule (per-crate `ensure_schema`); whether `hsscrap` contracts are adopted; whether the feature starts while WP-0351..0355 are open.

</topic>

<topic id="risks-and-sequencing" summary="Failure scenarios of splitting while building, with controls">

# Risks of splitting and building at once

| Failure scenario | Control |
|---|---|
| Open packets WP-0351..0355 edit the same giant files; conflicts and re-proof | Additive-only edit budget; no existing code moves before WP-0354 closes |
| Lockfile unification silently changes a dependency version app-wide | Existing crates stay excluded; unification is its own packet with a tree diff |
| Feature crates quietly start depending on the engine | Manifest check in tests; only `*_host` may |
| Raw SQL spreads across 12 crates; a bulk write holds a conflict storm | Table ownership, chunked writes, typed conflict, one writer per table family |
| Each crate adds its own poller or lane | One lane, one executor; UI polls one visibility-gated loop per page |
| Per-item round trips repeat the socket-exhaustion incident | Port offers batch calls only for lists; reuse the single keep-alive client |
| Bridge and UI command definitions drift | One registry; manual-equality test |
| Seams built speculatively, feature needs differ | 0357 ships with one real consumer (subjects) as its acceptance case |
| Crate count balloons | Cap 15; new crate needs a stated reason (dependency, reuse, rhythm) |

</topic>

<topic id="gaps-wins-questions" summary="Gaps, quality-of-life wins, resolved questions, operator questions">

# Gaps, wins and questions

**Gaps in the request.** "Small crates" alone does not stop growth: the giant shell files and the 6,365-line component grow through command lists and page modes, so the registry and the no-new-mode rule matter as much as the crates. New tables have no upgrade path. The manual renders one paragraph per topic. Facial keys tags by path, so tag sharing needs sha256 joins.

**Quality-of-life wins.** Crate tests run in seconds without building whisper. One command name serves UI, agent and manual. The Jobs page shows feature jobs for free.

**Technical questions resolved.** Workspace shape (virtual root, flat, staged); store access (trait port); plugin versus dispatcher (dispatcher first); new tables (per-crate `IF NOT EXISTS`); import rules (contract test); tag storage (existing tables plus side tables, pending shape check).

**Questions for the operator** (plain, with default):

1. Five earlier VoxVulgi jobs are still open. Start this feature beside them, or finish them first? Default: start beside them; new work only adds new files.
2. After the calendar, what do you want to see first: the new picture gallery, or tags and notes? Default: gallery.
3. Should the main Media Library get the new gallery right away, or after it has proven itself on the new page? Default: after.
4. May Facial get one small change later so it can read VoxVulgi's hand-over list? Default: yes.
5. For the old job folders: migrate the newest one first as a trial? Default: yes, as a dry run that moves no files.

</topic>

<topic id="sources" summary="What was read and what was rejected">

# Sources

Read: [Large Rust Workspaces](https://matklad.github.io/2021/08/22/large-rust-workspaces.html) (flat `crates/`, virtual manifest, folder = crate name); [Fast Rust Builds](https://matklad.github.io/2021/09/04/fast-rust-builds.html) (graph shape, non-generic boundaries, proc-macro and build-script cost); [Cargo workspaces reference](https://doc.rust-lang.org/cargo/reference/workspaces.html) (inheritance tables, `exclude`, explicit resolver, opt-in lints); [Tauri plugin development](https://v2.tauri.app/develop/plugins/) (commands denied by default, permission files, `plugin:name|command`); [Tauri calling Rust](https://v2.tauri.app/develop/calling-rust/) ("you cannot call invoke_handler multiple times"); [Tauri project structure](https://v2.tauri.app/start/project-structure/) (search snippet only: `src-tauri` may be a workspace member); [Feature-Sliced Design overview](https://feature-sliced.design/docs/get-started/overview); [bulletproof-react project structure](https://github.com/alan2207/bulletproof-react/blob/master/docs/project-structure.md); local asset catalog and `hsscrap/README.md`; VoxVulgi manifests, `surreal_trial.rs` (lines 139–290), `build.rs`, `build_desktop_target.ps1` (target-dir lines), `capabilities/default.json`.

Rejected: nested crate folders; making `SurrealTrial::query` public; moving the store client first; a Tauri plugin per feature for the first cut; new `LibraryPage` modes; one crate per small module; Feature-Sliced Design's full seven layers (three suffice).

UNVERIFIED: Spacedrive's current crate layout (search returned forks only); current Tauri CLI handling of glob workspace members; inheritance through outside-workspace path dependencies; numeric crate-size norms; asset catalog freshness; `Lane::claim` serving two budgets; shapes of the existing tag tables.

</topic>
