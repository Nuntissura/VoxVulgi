---
file_id: wp-0367-sourcebook-capture-refinement
file_kind: refinement
updated_at: 2026-12-10
---

<topic id="scope" wp="WP-0367" summary="What the packet does and why">

# Scope

Packet 11 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery row 11: "| 11 | 0367 | Capture, repair, fixes, guard, host gate, on fixtures | Each crash row recovers; one proof per fix; track limit 4, two rows on one host: interval held; spike 9 | 9, G2 |"). The operator said "start 11" on 2026-12-10 and decided OD1 (asset writes allowed for the address guard E18 and the pacing gate E20) and OD2 (code waits for gate G2). Contract: `WP-0367_SOURCEBOOK_CAPTURE_v1.json` (decisions `D-2026-12-10-wp0367-*`, status READY_FOR_REVIEW); spec: `PRODUCT_SPEC.md` VV-0367-POLICY-001 to 033 and `TECHNICAL_DESIGN.md` VV-0367-TD-001 to 053, directly above the WP-0366 sections. Review 1 (FAIL: 1 blocker, 14 major, 23 minor) was applied with the lead's rulings and operator decision OD3 ("ferric forager is not finished yet": Ferric_Forager is not touched; the guard is a new asset under `assets/`); decision `D-2026-12-10-wp0367-review-1` lists every finding. The recheck (1 major, 9 minors; all review-1 findings verified fixed) was applied with the lead's ruling on N1; decision `D-2026-12-10-wp0367-review-2` lists those. Recheck 2 (1 major, 3 minors) was applied as `D-2026-12-10-wp0367-review-3`.

What the packet does, for a reader with no context:

- Sourcebook will later fetch pictures from public sites (packet 12 on). Before it may make one live request, this packet builds and proves, on fixture hosts only, the parts that keep such fetching safe and recoverable.
- One capture sequence: a fetched picture is hashed in memory (the hash is its scrape id), written to `<data root>/.staging/cap-<scrape id>.part` and flushed, checked against known hashes, journaled with a pending `sb_fetched` row, placed by hard link at `<data root>/<3 hex>/<scrape id>.<type>`, registered by the Image Archiver's own transaction, recorded in Sourcebook's rows, and only then is the part removed.
- One startup repair: the existing safety-copy check gains a capture part that recovers every crash point within the shared 2 seconds, before job runners start.
- Eight always-on fixes for Sourcebook requests: pause before every request, stop on refusal, no automatic redirects, no cookie, address guard, whole-picture check, blocked is not empty, provider hosts refused; plus one honest client name and byte caps.
- Two new shared assets under the asset repository's `assets/` folder: `assets/address-guard` (`address_guard`, a dependency-free address classifier at least as strict as Ferric_Forager's private checks) and `assets/host-pacing-gate` (`host_pacing_gate`, a std-only per-host gate), wired by the new crate `voxvulgi_gates`. Ferric_Forager is not touched (OD3).
- Sourcebook keeps its fetch sources in its own table `sb_image_source`, with its own enqueue and authorization, so the operator's Image Archive actions never see, restart or take them over, and no Sourcebook source collides with an operator source's link.
- The operator's own Image Archiver jobs do not change at all.

Why: plan F10 (one capture sequence, one repair), F7 (one gate per host), Appendix D (the eight fixes, the guard in the resolver), E18 and E20 (guard and gate as assets, placed by OD3), and gate G2 (no collision with the open crawl-path packets).

</topic>

<topic id="current-state" wp="WP-0367" summary="Code facts read at 5e8bbec">

# Current state (read 2026-12-10, `main` at 5e8bbec)

## Crawler (`product/engine/src/image_batch.rs`, 2,365 lines)

- One ureq 3.2.0 agent per job (:306 to :315): browser user agent `DEFAULT_USER_AGENT` (:24), `http_status_as_error(false)`, 25 s timeout; only in the old fixture mode (`request_origin()` Some) `proxy(None).max_redirects(0)`; otherwise the proxy comes from the environment and 10 redirects are followed.
- Every page and picture request is `call_get_with_cookie` (:2026), which sends the typed-in cookie to any host. Page bodies are read with no cap (:404); picture bodies with no cap (:1697); nested pages with 2 MiB (`MAX_INLINE_HTML_BYTES`).
- The only pause is `delay_ms` after each page (:530); none between pictures or variants (up to 24 per candidate).
- Non-2xx answers are counted and the crawl goes on; no Retry-After handling anywhere; an HTML answer in a picture slot is parsed as a nested page.
- The chosen picture is named `<host>/images/<stem>_<12 hex><ext>` (:1787), written at its final name with `create_new` and no flush (`write_selected_image` :1878), then `finalize_guarded`; on failure `cleanup_failed_output` (:1798) may delete it.
- `ImageAcquisition` (:199 to :215) already has defaulted methods (`request_origin`, `finalize_guarded`, `cleanup_failed_output`, retries); implementers: `UntrackedImageAcquisition` (:219), the tracking tests' `Tracker`, and `Acquisition` (`surreal_trial_images.rs`:608).

## Store side (`surreal_trial_images.rs`, 793 lines)

- `finalize_guarded` (:683) drops the page link, refuses a path outside the job folder (:687) and THROWs when a library item already has the path (:701); it writes library_item, ingest_provenance, library_download_lineage and the identity under the engine write lock without entering the kernel's lock-order levels.
- Manual admission skips the pause and due tests (:203, :225); the operator scan needs `active` (image_subscription_due).
- `run_trial_images` (:342) writes `image_manifest.csv` and `image_summary.json` into the job folder.

## Sourcebook crates

- Kernel: `EntryKind` with 26 value kinds; `subject_of` exhaustive; lock levels SaveLock 10 < EngineWrite 20; the save gate enters SaveLock (:101).
- `voxvulgi_sourcebook::repair::plan_repair` ("rows are the truth") skips any line whose `subject_of` is None (`field_key`).
- Host `run_repair` (schema.rs :245 to :276): 2,000 ms, the tail from the last checkpoint minus one chunk, then `sweep_staging` (:210) which removes only `attach-<uuid>.part` older than an hour (`voxvulgi_calendar` attach.rs :162 to :175).
- `sb_capture` (adopt) is batch-keyed and read by the calendar shelf, placement and adopt's shelf as "brought in from an old job".
- `voxvulgi_handoff` already has the `.part`, hash and hard-link pattern (Placer, `recover_part`, never rename).
- Sizes: host 4,286 of 4,400; sourcebook 4,640; adopt 3,300; handoff 889; kernel 2,137; 14 crates.

## Fixture and network facts

- No address guard anywhere in the product (no loopback or private checks); the old fixture origin is one `http://127.0.0.1:<port>/` and is not named in capabilities.
- ureq 3.2.0 (read in `~/.cargo/registry`): `unversioned::resolver::Resolver::resolve(&Uri, &Config, NextTimeout) -> Result<ResolvedSocketAddrs, Error>` with `ResolvedSocketAddrs = ArrayVec<SocketAddr, 16>`; `Agent::with_parts(config, connector, resolver)`; `run.rs` resolves the target only when no proxy applies; `max_redirects(0)` returns the 3xx answer.
- The installed startup refuses any `--surreal-` argument; the installed-proof startup accepts only its own flag.

## Gate G2

Closed on 2026-12-10. The fallback opens after 2026-12-11 23:49:44 +0100 if no open packet touches `image_batch.rs`, `surreal_trial_images.rs` or `surreal_trial_workers.rs` before then (last change 875860e, WP-0355). OD2: crawl-path code waits for the lead's G2 record.

## Assets

VoxVulgi already consumes `handshake_canonical_json` by git revision. Ferric_Forager owns an address guard that is `pub(crate)`, reqwest-bound, edition 2024 and rust-version 1.97.1 (VoxVulgi: 1.91.1, edition 2021), and Ferric is unfinished (OD3; START_HERE.yaml `product_implementation_started: false`), so it cannot own the shared guard now; its two check functions (fforager-net `address.rs` :69 to :106, fforager-transport `policy.rs` :978 to :1021 at 388f29fb) are the strictness reference: IPv6 only inside 2000::/3 minus special ranges, NAT64 and 6to4 refused, three IPv4 ranges the first contract draft lacked (192.31.196/24, 192.52.193/24, 192.175.48/24). No asset owns per-host pacing. The canonical branch already keeps assets under `assets/` (face-measure, hskernel, packet-flow, prompt-document); GLOBAL-ASSETS-012 puts new ones there.

## Review-1 code facts (read at 5e8bbec)

- `ENQUEUE_IMAGE_SUBSCRIPTION` (`surreal_trial_images.rs`:47 to :70) and `Acquisition::start_source` (:464 to :471) refuse an image source that is not active; both run paths call `start_source`.
- The installed profile's `run_images` (`surreal_parity_installed_sources.rs`:779 to :818) builds its own `Acquisition` and calls `run_image_batch_download_tracked` directly, never `run_trial_images`.
- The operator's add-again and restart (`surreal_desktop_subscription_stop.rs`:151 to :191) match image sources by `source_url` and set `active` 1; `idx_vv_image_subscription_source` is UNIQUE; `UPSERT_IMAGE` keeps unknown fields.
- A failed `download_image_batch` with a `source_subscription_id` gets `auto_retry_class` `ended:source_check` (`surreal_trial_work_store.rs`:576 to :577).
- The crawler creates `<output>/<host>/images` per candidate (`image_batch.rs`:455 to :461, :544 to :546); `prepare_media_item` stores `media_path.to_string_lossy()` of the canonical path (verbatim `\\?\` on Windows) and creates a derived folder.
- `voxvulgi_handoff` `sniff_type` has no AVIF or HEIC magic and falls back to the extension; `place.rs`:33 `LINK_UNSUPPORTED_CODES` [17, 1, 50, 1142].
- The save gate answers BUSY when `MAX_WAITING` saves wait (`save_gate.rs`:107 to :110).
- Recheck N1: a failed job with track `image_archive` and no `source_subscription_id` is lane `single` (`surreal_trial_work_store.rs`:758 to :761); `finish_trial_failure` stores `stored_retry(work, failure, work.lane())` (:1377); `RetryProvider::of` answers Images for a non-recurring `download_image_batch` (`surreal_desktop_auto_retry.rs`:167), so without a guard a failed Sourcebook job would be reopened automatically.
- Recheck N3, N4: `LINK_UNSUPPORTED_CODES` is public and re-exported (`voxvulgi_handoff/src/lib.rs`:23) and pinned by `tests/wp0365_place.rs`; the installed path's `run_images` is `pub(crate)` in a private module, reachable from tests only through `SurrealTrialWorkers::start_desktop` (`surreal_trial_workers.rs`:142).

</topic>

<topic id="research" wp="WP-0367" summary="Research basis: sources, patterns, reuse, rejected options, selected approach, risks, validation">

# Research basis

## Sources checked

Field research of 2026-12-10 (`03_field_research.md` in the lead's scratch folder; each claim checked against its source or marked UNVERIFIED there), plus the code and spec reads above:

- Crash-safe files on Windows: Rust std `rename` and `sync_all` source; tempfile 3.27 and atomicwrites 0.4.4 source; restic local backend (no directory sync on Windows, write-once files, data before index); borg `SaveFile`; git loose objects (hash first, link then unlink, byte compare on collision); Immich `StorageCore.moveFile` (write-ahead intent row, verify, delete the intent last); gallery-dl `.part`; Go `robustio` (retries access denied, sharing violation and file-not-found on Windows within about 2 s; this packet retries 5, 32 and 33, lock violation, and not file-not-found); Win32 docs for MoveFileExW, FlushFileBuffers, CreateHardLink; OSDI '14 crash-consistency work via Dan Luu.
- Address guard: IANA IPv4 and IPv6 special-purpose registries; Rust `Ipv4Addr`/`Ipv6Addr` stability table (`is_global` still unstable; `to_ipv4` maps `::1`); Stripe Smokescreen (CGNAT, NAT64, 6to4, Teredo helpers); crates `ipnet`, `ip_network`, `antissrf`, `agnt-tools` (reference only); ureq 2.12 and 3.2/3.6 resolver, agent, connector and `run.rs` source; ureq's note that `unversioned` breaks in minor releases.
- Pacing: Scrapy downloader slots and AutoThrottle; Scrapy RetryMiddleware (no Retry-After); Heritrix politeness delay; Apache Nutch fetcher queue settings; colly LimitRule; governor 0.10 (GCRA, rate only, async waiting); spider-rs configuration; RFC 9110 §10.2.3 and §5.6.7 (Retry-After, three date forms); RFC 6585 §4; RFC 9309 (robots); Google's crawl-delay note; AWS backoff and jitter (formula UNVERIFIED line for line); httpdate 1.0.3.
- Offline testing: std `TcpListener` fixtures (15 repo files already), httpmock, wiremock, tiny_http, fail-rs; child-process abort harness; the power-loss limit (ALICE/Pillai).

## Patterns taken

- Make the bytes durable before anything points at them; remove the intent last (git, restic, Immich).
- Hash first, name by hash, publish without clobbering by `hard_link` and compare bytes on collision (git); never `rename` over a name (VoxVulgi's own VV-0364-TD-024).
- Temporary file on the destination volume (gallery-dl's `.part` beside the store; cross-volume moves lose atomicity and ACLs).
- Bounded retry of sharing and access-denied errors on Windows (Go robustio).
- Guard in the resolver, every hop, refusing the whole answer on any non-global address, returning only checked addresses (Smokescreen, ureq resolver design); `proxy(None)` because a proxy bypasses the resolver.
- Redirects followed in application code so each hop meets the scheme check, guard and pacing.
- One slot per host with an interval from response end (Scrapy, Nutch byHost, colly, Heritrix); jitter added only; Retry-After honoured with clamps; exponential wait; persisted daily caps and waits on wall time, intervals on `Instant`.
- Injected clocks, resolvers, sleeps and step observers instead of global failpoints; a child-process `abort()` for the crash proof.

## Reuse

- `handshake_canonical_json`'s consumption pattern (git rev in a manifest, pinned by workspace_rules) for the two new assets.
- `voxvulgi_handoff`'s `.part`/hash/hard-link pattern and `sniff_type`; `voxvulgi_adopt`'s `AdoptHost` (save sequence, data root, free space, ids) and in-memory test host; the host's `checkpoint_now`; the existing `void` kind; the existing save sequence and `item.hash` plan; `register_by_hash`'s `idx_sb_item_hash`.
- ureq 3.2.0 already in all three lockfiles (no new HTTP crate; operator "no large crates"); sha2 and hex already used.
- The engine's `ImageAcquisition` defaulted-method pattern, `media_source_identity` claims, `PhysicalOutputGuard`, the image tests' loopback fixtures; `SurrealTrialWorkers::start` and `store_harness.rs` for spike 9.
- WP-0366's proof scripts (profiles, monitor, hidden launch) and contract structure.

## Rejected options

- `std::fs::rename` or `tempfile::persist` to place a file: both replace an existing name on Windows; neither writes through.
- `MoveFileExW(MOVEFILE_WRITE_THROUGH)` without REPLACE: needs a direct windows-sys call in a Sourcebook crate (a new feature and dependency); `hard_link` plus remove is std and already proven in this repo.
- A copy fallback when hard links fail: silent, slower, and a second code path; refusing with a clear sentence is honest (data folder on NTFS).
- Directory `FlushFileBuffers` as a guarantee: undocumented for directories; stated as a residual risk instead.
- Writing straight to the final name (today's crawler): a crash leaves a truncated file that looks valid.
- Temporary files in `%TEMP%`: may be another volume.
- Reusing `sb_capture` for fetched pictures: every existing reader would treat them as brought in from an old job.
- Reusing `capture.def`: adoption lines are never replayed; its key is batch-based.
- Sourcebook sources as marked rows of the operator's `image_subscription` (the first draft): an archived row is refused by the enqueue and by `start_source`, an active one is restarted, edited, re-added or queued by the operator's own actions, and its UNIQUE `source_url` collides with an operator source (review 1 B1, M1).
- A per-job hook only in `run_trial_images`: the installed path bypasses it (review 1 M2).
- Building the guard inside Ferric_Forager (plan E18's wording): Ferric is unfinished (OD3) and its governance needs an EXPANDED packet, a branch and merge and artifact deletes (review 1 M11).
- A guard with an IPv6 deny-list and NAT64 or 6to4 unwrapping: weaker than Ferric's allow-list (review 1 M10).
- Treating every captcha widget as a challenge: ordinary comment and newsletter forms would block whole sources (review 1 M9).
- Removing a capture part whenever a row is settled: a name lost by a power loss would lose the only copy (review 1 M5).
- Fetch lines as value kinds: `plan_repair` would void a pending line ("rows are the truth") and restore would try to fold them.
- Handing the guarded ureq agent to the engine: the engine would need gates types or many callbacks; the port performing the request keeps every fix in one crate.
- The engine depending on `voxvulgi_gates`: forbidden by L9 and TD-003's spirit (Sourcebook crates stay out of the engine).
- A host copy of the address table, or moving VoxVulgi to Rust 1.97.1 / edition 2024 (plan E18 losers).
- `governor` (rate only, async waiting, no in-flight limit); Scrapy-style retries without Retry-After; per-job pauses (plan F7 loser); extending rss-acquisition's per-job backoff (E20 loser).
- `antissrf`, `ip_network`, `ipnet` as dependencies (young, stale, or not needed for a 40-line table inside the asset).
- `httpdate` (not std; the asset is std-only by E20); the date parser is small and tested with RFC 9110's examples.
- The `fail` crate (global state, no release since 2022) and wiremock (async).
- Names looked up on fixture profiles: a DNS query is network traffic; the name path is proven with an injected resolver.
- A test-only start command (VV-BUILD-AGENT-002); `Effect::Proof` is a test-only command class.
- Changing the operator's own jobs (cookie, browser name): outside Sourcebook (PLAN:338; L2).

## Selected approach

The contract's decisions: assets first (E20 std-only gate at `assets/host-pacing-gate`, E18 dependency-free classifier at `assets/address-guard`, at least as strict as Ferric's checks; Ferric untouched) published and pinned by git revision; kernel kinds `fetch.capture`/`fetch.second` without a fold subject and the two port traits; file steps in `voxvulgi_handoff`, rows and the capture repair in `voxvulgi_adopt`; `voxvulgi_gates` owns the guarded ureq agent, URL parsing, the pacing gate wiring, every fix, the job slot, `sb_host` and `sb_image_source`; the engine gains one port file, five defaulted `ImageAcquisition` methods with the job slot and exit guard in `run_image_batch_download_tracked` (both run paths), a Sourcebook mode of `Acquisition`, and `ENQUEUE_SOURCEBOOK_IMAGE` with its own authorization (after G2); the host installs the ports before job runners, runs the capture repair inside the one startup repair and serves `sourcebook.fetch.start` on isolated fixture profiles only; live-off in this version. It is field-aligned (intent before bytes, hash-named no-clobber publication, resolver guard with app-side redirects, per-host slots with Retry-After) and project-appropriate (no new HTTP crate, no engine dependency on Sourcebook crates, the operator path and the operator's sources untouched, the existing save sequence and startup gate reused).

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| Antivirus or the indexer holds a handle during link or remove | Bounded retry on OS errors 5, 32, 33 (2 s), then a clear failure; the part stays and the repair finishes later |
| Data folder on a disk without hard links (exFAT, some NAS) | Refuse with "move the data folder to an NTFS disk"; no silent copy |
| Power loss after the hard link | Stated residual risk; the repair treats a lost name as after S4 and re-places from the part |
| ureq minor update changes the resolver API or call sites | `~3.2.0` pin, a lockfile test, guard tests rerun on any change |
| Environment proxy bypasses the guard | `proxy(None)`; child-process bypass test with a control |
| DNS rebinding | Resolver returns only checked addresses; names off in this version; alternating-answer test |
| A site's absurd Retry-After | Clamped 1 s to 7 days; past dates are 1 s |
| Clock jumps | Intervals on `Instant`; persisted waits clamped to now + 7 days |
| A pending capture missed after a checkpoint | Pending rows survive checkpoints; parts mark unsettled captures |
| A crash leaves an orphan part forever | Repair case C1 removes it; C2 leaves only a part it cannot explain and counts it |
| The capture repair exceeds 2 s | Shared deadline checked between cases; idempotent; at most 64 pending rows per start |
| A Sourcebook job runs with the operator's agent | Fail closed without ports; the mark only from `ENQUEUE_SOURCEBOOK_IMAGE` |
| A Sourcebook source is taken over by the operator's actions or an older build | Own table `sb_image_source` no operator path names; `start_source` authorizes only the source's last job; rollback proof requires no queued Sourcebook job |
| Earlier tests block a microtask | Every changed line named in decision earlier-tests; grep before editing |
| Asset publication drifts or conflicts | create-assets bootstrap, parity before and after, helper-only publication, fresh reread, no force-push |
| A capture save fails or the gate is busy | BUSY retried 3 times, then the stop "not saved" with the part kept; `CapturePort::ready` refuses jobs while saves are off |

## Validation plan

Unit tests with injected clocks, resolvers, sleeps, observers and counting file layers in the assets, kernel, handoff, adopt and gates; std `TcpListener` fixtures for the client and the fixes; engine tests with fake ports and ignored store tests; host store tests with the pinned server including spike 9's child-process abort at every crash point followed by the real startup routine and reruns through the crawler; the existing image tests at the G2 baseline and twice after; the governed core build at 0.2.1; hidden proofs P01 to P22 on isolated profiles against a three-port fixture host with expectations written before any run by an agent other than the implementers; restore, rollback, startup-order, quiet and asset-parity proofs.

</topic>

<topic id="scope-edges" wp="WP-0367" summary="Scope edges and non-goals">

# Scope edges

- In: Sourcebook-owned image jobs only; fixture hosts only; isolated `--agent-headless` profiles only; one manual topic; no new screen or control.
- In, minimum for running by hand (L17): `sb_image_source`, its enqueue and authorization, and `sourcebook.fetch.start`.
- In, assets: `assets/host-pacing-gate` and `assets/address-guard` (both new). Out: any Ferric_Forager change (OD3; Ferric may adopt the guard later).
- Edge: `surreal_trial_workers.rs` and `surreal_parity_installed_sources.rs` stay closed unless spike 9 shows a need and the lead amends the contract first.
- Edge: the job slot keeps a waiting Sourcebook job in its image-track place; packet 12 may revisit queue priority (plan's UNVERIFIED queue priority).

# Non-goals

- The clock, listers, walks, settle call, summary line, manual-action fix, robots rules (packet 12).
- Hand-ins, the link pair, the operator's tick before a first fetch (packet 14); agent tasks (15).
- Any live request; names looked up; public addresses.
- Restore of `sb_fetched` rows (12).
- Any change to the operator's own image jobs, including the cookie fault (its own packet).
- `jobs.rs`, the work store, the store client, the engine manifest and lockfile, `voxvulgi_sourcebook`.
- Authority text (CLAUDE.md, AGENTS.md, build_rules.md, PROJECT_CODEX.md).

</topic>

<topic id="microtask-plan" wp="WP-0367" summary="Microtasks, order and gates">

# Microtask plan

| MT | What | Starts after | Main acceptance |
|---|---|---|---|
| MT-01 | Asset `assets/host-pacing-gate` (E20), published | lead confirm | A01, A48, A53 |
| MT-02 | Asset `assets/address-guard` (E18, OD3), Ferric-parity tested, published; Ferric untouched | lead confirm | A02, A48, A53 |
| MT-03 | Kernel kinds and port traits (stubs first) | lead confirm | A05, A06 |
| MT-04 | Handoff capture steps, adopt rows and capture repair, restore and sweep tests | MT-03 stubs | A09, A10, A13 to A16, A19, A30 |
| MT-05 | `voxvulgi_gates`, manifests, locks with the published revision, workspace rules | MT-01, MT-02 published; MT-03 stubs | A03, A04, A20 to A31, A34, A45 |
| MT-06 | Engine port file, five hooks with the job slot and exit guard, Sourcebook mode, `ENQUEUE_SOURCEBOOK_IMAGE` and its authorization | G2 record; MT-03 stubs | A06 to A08, A11, A17, A18, A35 to A37, A49, A52 |
| MT-07 | Host and src-tauri wiring, spike 9, installed-path and operator-row store tests, earlier count lines | MT-04, MT-05, MT-06 | A04, A12, A13, A16, A32, A33, A39, A40, A50, A51 |
| MT-08 | Manual topic | lead confirm | A38 |
| MT-09 | S0 spec (done), fixture host, expectations, build, proofs P01 to P22, summary text | S0 now; S1 after MT-01 to MT-08 | all proofs |

Gate G2 (OD2, lead ruling on review 1): at a check time T after 2026-12-11 23:49:44 +0100, after `git fetch`, no commit on any local ref touches `image_batch.rs`, `surreal_trial_images.rs` or `surreal_trial_workers.rs` with a commit time later than T minus 14 days, and none of them is changed in any worktree; WP-0354 and WP-0355 are named as open packets whose later commit restarts the check; then the anchors are re-read at HEAD (the no-branch "rebase") and the image tests run first. CARGO_TARGET_DIR is always the absolute `<repo root>\product\desktop\build_target\cargo_cache`.

Process rules follow WP-0366's common rules: compile only after the foreign-compiler check and the 24 GB memory gate, shared warm target, `-j 4`, offline (one logged online fetch in MT-05), bundled runs, no release builds in MT-01 to MT-08, hidden runs only, no deletes, scripts as files, nothing committed in VoxVulgi; the asset microtasks commit and publish only through the create-assets helper.

</topic>

<topic id="red-team" wp="WP-0367" summary="Red team: risks, failure scenarios and minimum controls (each an acceptance item)">

# Red team

| Risk | Failure scenario | Minimum control (acceptance) |
|---|---|---|
| A store file is overwritten | A second capture of different bytes under one name replaces a stored picture | Hard link only, byte compare on an existing name, "store conflict" stop, source test without `rename` (A09, A10) |
| A crash leaves a picture half-written in the store | The process dies during the write and a truncated file sits at a final name | Bytes go to a flushed part first; the final name appears only by hard link of a whole part; repair cases (A09, A12) |
| The repair deletes user data | A repair bug removes a store file or a file outside `.staging` | Only `part_path` names are removable (source test); C2 and C8 leave unexplained files; harness asserts no store file removed (A09, A12, A13) |
| A pending capture is voided as "never committed" | `plan_repair`'s rows-are-truth rule voids a fetch line | Fetch kinds have no fold subject; their own repair; existing repair tests unchanged (A05, A13) |
| A pending capture is forgotten after a checkpoint | Automatic checkpoints move past a pending line | Pending rows written at S4 and read by the repair (A13, A15) |
| The staging sweep removes a capture part | The hourly sweep matches `cap-*.part` | Sweep unchanged (attach only), test with a 2-hour-old capture part, repair before sweep (A14) |
| The repair overruns the 2 s start budget | Many parts or large pictures to re-hash | Shared deadline, 64 pending rows per start, idempotent cases, five-start proof (A13, A39) |
| A row is registered by local import after a crash | The retry path calls `desktop_import_local_file` | Registration only through the crawler's transaction; harness checks provenance and lineage; source test (A12, A17) |
| Lock-order inversion between save lock and engine write lock | A capture save runs while finalize holds the engine lock | EngineWrite entered on the crawler side; debug panic test; saves outside engine sections (A18) |
| The guard is bypassed by an environment proxy | `HTTP_PROXY` set on the operator's machine makes ureq skip the resolver | `proxy(None)`; child-process test with a control (A20) |
| The guard is bypassed by a redirect | A public page redirects to `169.254.169.254` | Redirects in code, each hop through the resolver; app-boundary redirect proofs (A23, A25) |
| The guard is bypassed by DNS rebinding | A name answers public then private | Names off now; resolver returns only checked addresses; alternating-answer test (A25, A31, A34) |
| The guard is bypassed by an embedded IPv4 | `::ffff:127.0.0.1`, `64:ff9b::a00:1`, `2002:7f00:1::1` | Unwrapping in the asset; range-edge tests; app-boundary links (A02, A25) |
| A live request leaks from a proof | A fixture page links a real site and the app fetches it | Live off (names and public addresses refused), start only for fixture origins, fixture logs and guard counters (A34, A42) |
| A site is hammered | Two Sourcebook jobs, track limit 4, hit one host together | One request in flight per host, interval from response end, job slot (A21, A32) |
| A refusal is ignored | The app retries during a 429 wait or a manual start ignores it | Stop at once, persisted wait, `check_manual` refusal (A22) |
| An absurd Retry-After stalls the source forever | A site answers Retry-After of ten years | Clamp to 7 days; clamp on read after a clock jump (A22) |
| A cookie or a referrer leaks to a site | The owner job's params carry `auth_cookie` | No cookie parameter in the port, no cookie store, header-set test with `auth_cookie` set (A24) |
| A short or poisoned picture is stored | A cut transfer or a markerless file is registered | Length and end-marker check; stop "short file"; nothing written (A26) |
| A challenge page is counted as "nothing found" | A site's bot wall returns 200 with HTML | Marker list; control-page rule; stop "blocked" (A27) |
| Provider pictures are scraped behind the operator's subscriptions | A page embeds YouTube or Instagram image servers | Refused domains, never resolved or requested (A28) |
| Memory exhaustion | A host serves an endless body or a compression bomb | Caps after decoding with `take(cap + 1)` (A29) |
| The disk fills | Captures continue on a nearly full data disk | Disk stop before every part write (A30) |
| A Sourcebook job runs with the operator's agent | Ports are not installed (install error) and the engine falls back | Fail closed with a sentence and no request (A36) |
| A Sourcebook source is fetched without Sourcebook rules or the operator's source is changed | The operator's add, restart, edit or scan picks a marked row; an older build queues it | Own table `sb_image_source`; store tests of every operator action against a profile holding both; operator rows hashed in every proof; rollback proof (A35, A41, A49, A50) |
| The operator's image jobs change | A shared code path alters UA, cookie, redirects or naming | Defaulted hooks; operator-options test; three saved image-test runs; diff review (A07, A08) |
| The fixture permit opens loopback broadly | Any 127.0.0.1 port or 127.0.0.2 is reachable on a test profile | Exact socket permit; unlisted-port and 127.0.0.2 listeners log nothing (A25, A33) |
| The fixture flag works on the operator's app | A typo or a script passes the flag to the installed app | Installed and installed-proof startups refuse it (A33) |
| Assets drift or are copied into VoxVulgi | A host copy of the classifier or gate appears, or the pinned revision is stale | Git rev pin, lockfile source check, parity before and after, no copy (A01 to A03, A48) |
| The guard is weaker than the code it should later serve | A deny-list lets reserved or site-local IPv6 through once names are on | Allow-list inside 2000::/3, NAT64 and 6to4 refused, the union of Ferric's IPv4 lists; a parity test with Ferric's lists as data (A02, A25) |
| Earlier tests are changed beyond counts | A microtask rewrites an older assertion to pass | Only the lines of decision earlier-tests; before and after name lists (A40) |
| The job slot is skipped on the installed profile | Two Sourcebook jobs run at once there | Slot and exit guard in `run_image_batch_download_tracked`; installed-path store test (A32, A52) |
| A torn part blocks a picture for ever | A crash mid-write leaves a part that later reads as a store conflict | Torn parts are replaced and removed; PartHalfWritten crash point (A09, A12) |
| A lost name loses the only copy | A power loss after the link, then the repair removes the part | Parts removed only when torn, when the store file holds the bytes, or when nothing names them; lost names placed again (A12, A13) |
| A committed capture is never recorded | The repair looks up the library item by a different path string | Exact `media_path` rule tested against the real `finalize_guarded` (A17) |
| A failed save loops or is silent | BUSY or a failed journal append inside a capture | Three retries, then "not saved" with the part kept; next start's C7 (A51) |
| An ordinary page reads as blocked | A comment form with reCAPTCHA stops the source | Widget markers count only on non-2xx, in the title or on an empty page; negative fixture (A27) |
| A failed Sourcebook job is reopened automatically or after a rollback | The Images automatic retry reopens it; an older build runs it unguarded | Every error that can be a stop is one; `stored_retry` returns None for `sb_owner` jobs; P18 requires no failed Sourcebook job with a pending retry and no reopened job (A41, A55) |
| A re-placed part leaves an unreferenced store file | An `sb_item` hash of a picture stored elsewhere makes C9 place a part | C9 places only for an `sb_fetched` row or a library item at the store path (A13) |
| Ordinary pages read as blocked, or real walls pass | Widget markers judged without the parsed page | `widget_marker` in the reply, decided by `page_seen` for every parsed page and nested HTML (A27) |
| A stopped Sourcebook job is failed by the worker | The start page is skipped, so the summary has no crawled page and a page failure reason, and `execute_attempt` (`surreal_trial_workers.rs`:1236 to :1240) fails the job | Every start-page skip or non-HTML start answer is the stop blocked with no page failure reason; store tests on both run paths (A27, A37) |
| Two asset publications collide | MT-02 publishes on a moved remote | Sequential publication with a fresh before-use; each commit diffed against its parent (A01, A02) |
| Startup order regresses | The capture repair or the port install runs after job runners | Source-order test; app-boundary trace order; five-start timing (A39) |
| A trace leaks fixture or site links | Rows built from requests carry URLs | Rows built field by field with hosts only; trace grep (A45) |
| Proofs confirm their own assumptions | The implementer writes the expectations after seeing results | `expected.json` written first by another agent and read by the lead (A47) |

</topic>

<topic id="open-decisions" wp="WP-0367" summary="Open decisions with defaults">

# Open decisions (defaults used until the lead or the operator decides)

Operator questions first.

1. Client name `VoxVulgi/<version> (personal archive)` with User-Agent and Accept as the fixed headers and no Referer; hotlink-protected image hosts then answer 403, which stops the source and waits. Default: as written. Alternatives: another name; a same-site Referer.
2. The cookie fault of the operator's own image jobs gets its own packet. Default: separate packet.

For the lead:

3. Live-off in packet 11 (names off, public addresses off, start only on fixture profiles). Default: as written.
4. TikTok CDN names and `ggpht.com` in the refused list are NOT_INSPECTED. Default: as written, checked in packet 12.
5. Guard refusal of a picture link is a skip; of a page or redirect a stop; provider hosts always skip. Default: as written.
6. A stopped job ends succeeded with `end_reason`; a cancel stays a cancel; every error that can be a stop is one; a job carrying `sb_owner` never stores an automatic retry (verified that it otherwise would: `surreal_trial_work_store.rs`:758 to :761, :1377; `surreal_desktop_auto_retry.rs`:167). Default: as written (lead ruling on recheck N1).
7. Picture types from the bytes only; SVG refused. Default: as written.
8. E21 not used in this packet (licence gaps). Default: packet 12 decides.
9. Withdrawn: the assets live under `assets/` (lead ruling, GLOBAL-ASSETS-012).
10. Byte caps 8 MiB, 64 MiB and 2 MiB for HTML in a picture's place. Default: as written.
11. Part removed last; pending rows at S4; lost names placed again. Default: as written.
12. Manual topic after "Sourcebook: gallery". Default: as written.
13. Restore skips fetch kinds, `sb_fetched` and `sb_image_source`. Default: packet 12 restores them.
14. `sourcebook.fetch.start` is a Write command (count pins change). Default: as written.
15. Sourcebook sources in `sb_image_source`; an older build would run a Sourcebook job still queued at rollback, or one the operator retries by hand there, as an ordinary image batch (none exist outside test profiles now, and none carries an automatic retry); packet 12 must close this. Default: as written.
16. Track limit surface on an isolated profile NOT_INSPECTED. Default: store test stands in if needed.
17. Withdrawn (OD3): no Ferric dependency.
18. ureq's exact extra request headers NOT_INSPECTED. Default: Connection allowed; MT-05 records the set.
19. WP-0353's fixture method for one ignored image test NOT_INSPECTED. Default: NOT_RUN with reason if not reproducible; the lead decides.
20. Two assets rather than one asset with two crates. Default: as written (independent reuse).

</topic>

<topic id="spec-drift" wp="WP-0367" summary="Spec drift recorded and settled by VV-0367 rules">

# Spec drift

- VV-0356-TD-002 gives `voxvulgi_gates` the lister, host gate, address guard and block rules; E18 to E20 moved the guard and gate to assets and the lister to rss. Settled by VV-0367-TD-002.
- PLAN:173 and VV-0356-TD-014 say "rename"; VV-0364-TD-024 and VV-0365-TD-012 never rename. Settled by VV-0367-TD-012 (place by hard link).
- `.staging` is missing from VV-0364-POLICY-022's fixed names although WP-0362 writes attachment parts there. Settled by VV-0367-POLICY-006.
- The fix count: `round_3/acquisition.md`:19 says six; its table and `critique_scope_feasibility.md`:133 have eight. It is eight (VV-0367-TD-045).
- The plan's `sb_capture` row for a fetched picture is an `sb_fetched` row (VV-0367-TD-014).
- Plan steps 1 and 2 swap; the part is removed last; the repair also reads pending rows (VV-0367-TD-012, TD-018, TD-019).
- VV-0362-POLICY-050's sweep removes only attachment parts (VV-0367-POLICY-007, TD-020).
- VV-0356-POLICY-033 and VV-0356-TD-035 named hand-ins; the refusal holds for every Sourcebook request (VV-0367-POLICY-017, TD-031).
- PLAN:293 and PLAN:674 call asset discovery BLOCKED; it passed on 2026-12-03 (not edited: the plan is research).
- E21 is not used in this packet (VV-0367-TD-045).
- E18 said "inside the Ferric_Forager asset"; OD3 makes it `assets/address-guard` (VV-0367-TD-005).
- L17, VV-0356-TD-025 and VV-0356-TD-046 ("image-source row carrying the owner mark") become `sb_image_source` (VV-0367-TD-047; VV-0367-POLICY-021 amends VV-0356-POLICY-035's owner mark).
- VV-0356-POLICY-032 and VV-0356-TD-037 (the tick) are amended for fixture origins (VV-0367-POLICY-029, TD-035); VV-0356-TD-038 (lister in `voxvulgi_gates`) by TD-002; the "nothing deletes" rules VV-0359-POLICY-013, VV-0364-POLICY-029 and VV-0365-POLICY-031 by POLICY-030.

</topic>

<topic id="review-1" wp="WP-0367" summary="Review 1 and how it was applied">

# Review 1

The independent review of 2026-12-10 failed the first draft (1 blocker, 14 majors, 23 minors). The lead ruled on it (`lead_review1_rulings.md`) and the operator added OD3. Every finding was applied; none was rejected (M11 and minor 14 became moot under OD3). Decision `D-2026-12-10-wp0367-review-1` lists each finding with where it was applied. The main changes:

- B1, M1: Sourcebook sources moved out of the operator's `image_subscription` into `sb_image_source`, with `ENQUEUE_SOURCEBOOK_IMAGE` and a Sourcebook authorization in `start_source`.
- M2: the job slot, the exit guard and the job-end hook moved into `run_image_batch_download_tracked`, so the installed run path holds them too.
- M3: no `<host>/images` folder and no derived data in the job folder for Sourcebook jobs.
- M4, M5, M6, M7: torn parts replaced, lost names placed again, the exact `media_path` rule, and the stop "not saved".
- M8, M9: short bodies reach the whole-picture check; captcha widgets count only in context.
- M10, M11, M12 with OD3: the guard is `assets/address-guard`, at least as strict as Ferric's checks, and both assets sit under `assets/`; Ferric is untouched.
- M13: `url` in `voxvulgi_gates`, free space from the host, links hashed as serialised by the engine.
- M14: the G2 check as the lead wrote it.
- Minors 1 to 23: host re-exports for src-tauri, picture types by bytes, trailers accepted, trailing-dot hosts, saturating Retry-After, NO_PROXY cleared, link codes reused, four spec amendments, rollback counts, G2 base, proof paths, absolute target folder, the identity link on known pictures, removed items, nested HTML caps, cancels, test pins, scoped frontend runs, repair budget, the Referer question and ignored-test setup.

The spec sections were rewritten inside the WP-0367 sections only; outside them both files equal HEAD.

</topic>

<topic id="review-2" wp="WP-0367" summary="The recheck and how it was applied">

# Recheck (review 2)

The recheck of 2026-12-10 verified all 38 review-1 fixes and failed the contract on one new major (N1) and nine minors (N3 to N11). The lead ruled to do both parts of N1. Every finding was applied; decision `D-2026-12-10-wp0367-review-2` lists each with its evidence.

- N1: failed Sourcebook jobs would get the Images automatic retry (lane `single`, `stored_retry`, `RetryProvider::of`). Now (a) every error that can be a stop is one: no ports give the built-in `Unavailable` port's stop, a `start_source` refusal and every crawl error but a cancel become the stop "failed"; and (b) `stored_retry` returns None for any job carrying `sb_owner` (MT-06, `surreal_desktop_auto_retry.rs`, plus at most 4 lines; new decision no-retry; A55). P18 now requires no Sourcebook job queued, running or failed with a pending retry, and checks that nothing is created or reopened; POLICY-026 names the case.
- N3: `place.rs` is not edited; `capture.rs` hard-links with std and compares by `final_state`.
- N4: the installed-path test enters through `SurrealTrialWorkers::start_desktop(.., true)`.
- N5: C9 re-places a part only for an `sb_fetched` row or a library item at the computed store media path.
- N6: the G2 wording everywhere points to decision g2.
- N7: the 500-source check is parenthesised and proven on the pinned server.
- N8: `FetchReply.widget_marker`, decided by `page_seen` for every parsed page and nested HTML.
- N9: HEIF compatible brands count.
- N10: `CapturePort::ready` writes and removes no probe file.
- N11: the two asset publications run in sequence with a fresh before-use, each diffed against its parent.

Spec changes stay inside the WP-0367 sections: POLICY-032 and TD-050 (no automatic retry) and TD-052 (recheck settled) are new; TD-010, 011, 013, 018, 030, 032, 037 and 046 and POLICY-023 and 026 were revised.

</topic>

<topic id="review-3" wp="WP-0367" summary="The second recheck and how it was applied">

# Second recheck (review 3)

The second recheck of 2026-12-10 verified all ten recheck-1 fixes and found one major and three minors. All were applied; decision `D-2026-12-10-wp0367-review-3` lists them.

- R2-1: `execute_attempt` (`surreal_trial_workers.rs`:1227 to :1238) refuses a request with `auth_cookie` and fails a job with no crawled page and a page failure reason. That file is G2-gated but owned by no microtask of this packet and stays unedited. In Sourcebook mode `image_batch.rs` now turns every start-page skip and a non-HTML start answer into the stop blocked without a page failure reason, so the worker's check passes; store tests run both paths. The cookie case is proven at engine level, and the worker's refusal of a cookie-carrying job is recorded at the boundary.
- R2-2: without ports there is no capture port; both its uses are skipped.
- R2-3: repair case C6 uses `store_media_path(data root, scrape id, type)`.
- R2-4: the job row's lane `recurring` keeps Sourcebook jobs out of the automatic-retry backlog pass; it is marked as a field that must not change, and A55's store test runs that pass.

Spec changes stay inside the WP-0367 sections: POLICY-033 and TD-053 are new; POLICY-016 and TD-010, 011, 030 and 050 were revised.

</topic>
