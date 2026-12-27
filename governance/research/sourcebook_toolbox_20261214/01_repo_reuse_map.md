---
file_id: sourcebook-toolbox-repo-reuse-map
file_kind: research_report
updated_at: 2026-12-14
wp: WP-0373
author: research subagent, saved by the lead unchanged
---

<topic id="repo-reuse-map" wp="WP-0373" summary="What the app already has for the agent toolbox, with file and line">

REUSE MAP for the agent toolbox (read-only; all paths are under D:\Projects\LLM projects\VoxVulgi\product\)

## 1. Fetch client and pacing (crate voxvulgi_gates)

All of the fetch logic sits in `crates/voxvulgi_gates/src`, 951 src lines. The public API:

- **Fetcher** (`fetcher.rs`)
  - `Fetcher::new(FetchConfig, Arc<dyn StorePort>, trace)` at :89; `with_clock` at :95.
  - `info()` at :109 always returns `live:false`.
  - `check_start(url) -> StartCheck` at :116. Refusal order: input check, provider domain, guard precheck (`LIVE_OFF`), gate wait (`BUSY` with `retry_after`).
  - The private `fetch()` at :158-238 does one GET. In order: provider-domain refusal, guard precheck, cross-host redirect stop, `gate.acquire(key, class)`, ureq GET, manual redirects (5 hops, never https→http), byte caps, refusals.
    - Statuses 429/403/503 call `gate.record_refusal` with `Retry-After`; the challenge scan then decides between `Blocked` and `RateLimited`.
    - 404/410 are skipped. On success it calls `record_success`, then the challenge check.
  - It implements `FetchPort` (:272-320): `job_start` (disk-free check plus the one process-wide job slot), `get(job_id, url, RequestKind)`, `check_picture`, `page_seen`, `job_end`.
  - The other `FetchPort` implementation is the engine's `Unavailable` stub (fail closed, `engine/src/sourcebook_fetch_port.rs:33-64`).
  - `limits()` JSON at :73. `utc_text` at :58.
- **Port types** (`crates/voxvulgi_kernel/src/fetch_port.rs`): `FetchReply` :11, `StopReason` :23, `SkipReason` :66, `FetchFailure` :94, `FetchPort` trait :99.
- **Pacing** (`pace.rs`)
  - `gate_config()` :21: page every 2 s with a 2,000/day cap; picture every 1 s with a 5,000/day cap; 25% jitter; refusal wait 1 h doubling to 1 day; site wait clamped 1 s to 7 days.
  - `SbHostStore` :38 implements `host_pacing_gate::HostStore`. It stores `sb_host:<sha256(host_key)>` with fields `next_allowed_ms, wait_until_ms, wait_level, wait_reason, wait_status, day, pages, pictures`.
  - SQL: `READ_HOST_SQL` :15, `SAVE_HOST_SQL` :18. Key function `host_record_key` :33.
  - The gate itself (`Gate`, `Refused`, `Clock`) comes from the git asset `host_pacing_gate` (Cargo.toml rev 513b686…).
- **Address guard** (`guard.rs`)
  - `AddressPolicy{permit, names, public}` :20.
  - `GuardedResolver::new/check_host/check_answers` :64-100. Its `impl Resolver` at :107 wraps the `address_guard::validate_answers` asset. Rules `name_lookup_off` and `live_off`.
  - `GuardRefusal::from_error` :45.
- **Client** (`client.rs:17`): `build_agent()` sets no proxy, `max_redirects(0)`, statuses as answers, 30 s global and 10 s resolve timeouts, no cookies.
  - User-Agent: `client_name()` at `lib.rs:45` gives "VoxVulgi/<ver> (personal archive)".
  - `ACCEPT` header at `client.rs:11`.
- **URL rules** (`rules.rs`)
  - `parse` :16, `host_name` :24, `host_key` :30.
  - Refused domains: `SUBSCRIPTION_DOMAINS` (YouTube, Instagram, TikTok and their CDNs) :9 and `OUT_OF_REACH_DOMAINS` (X, Twitter, Weibo) :13; checked by `refused_domain` :39.
  - `is_redirect` :56, `redirect` :63, `same_host` :77.
- **Other checks**
  - Block/challenge markers: `challenge.rs` (`scan` :29, `is_html` :44).
  - Whole-picture check: `picture.rs:13`.
  - Job slot: `slot.rs`, `JobSlot::process/take`.
  - Caps: `lib.rs:31-42` (page 8 MiB, picture 64 MiB, 5 redirect hops, disk stops).
  - Tables `sb_host` and `sb_image_source`: `schema.rs:4`.
- **Robots: none.** No robots.txt handling exists anywhere. The only `robots.txt` hits are YouTube sign-in code (`engine/src/jobs/sign_in_window.rs:70`).

**What `sourcebook.fetch.start` does, end to end**

1. Descriptor at `gates/src/commands.rs:9` (Write, 4 KiB). URL check `check_start_url` at :18.
2. Dispatch at `crates/voxvulgi_sourcebook_host/src/registry.rs:64` calls `fetch::start` (`host/src/fetch.rs:89-108`). Input: `{source_url, max_pages? 1..200, default 20}`, plus an `operation_id`.
3. Order of checks:
   - Profile must be `ProfileKind::Headless`, else NOT_PERMITTED (`fetch.rs:90`).
   - Fetcher installed.
   - `check_start`.
   - `queue_runs` set.
   - `fetched::ready` (capture readiness).
4. It then calls `SurrealTrial::sourcebook_fetch_start` (`engine/src/surreal_trial_images.rs:373`). That runs `sourcebook_enqueue` (:60) and `ENQUEUE_SOURCEBOOK_IMAGE` (:30-47). It upserts the `sb_image_source` row (cap 500) and creates a `job` row of type `download_image_batch` (params `sb_owner=sourcebook`, `sb_source_id`, `max_pages`, `follow_content_links=false`, `allow_cross_domain=false`) plus a `trial_worker_ticket`.
5. It returns `{source_id, job_id, created, host, client_name}`.
6. The engine worker runs `run_trial_images` (:424), which calls `image_batch::run_image_batch_download_tracked` with an `Acquisition`. A Sourcebook-owned job uses the installed `FetchPort` and `CapturePort`.

**Why it only runs on test profiles with fixture hosts (three locks)**

- (a) `host/src/fetch.rs:90`: profile must be Headless.
- (b) `gates/src/fetcher.rs:96-100`: `with_clock` accepts only 0 to 4 `127.0.0.1` origins and hard-codes `AddressPolicy{names:false, public:false}`. `check_start` then refuses anything else with `LIVE_OFF` (:123).
- (c) The fixture origins come only from the flag `--surreal-sourcebook-fixture-origins` (`desktop/src-tauri/src/surreal_desktop_mode.rs:1999`, installed via `install_fetch` at :2188). Installed startups refuse that flag (test at :2890).
- Also, `fetch_capabilities_of` sets `start_served` only for Headless with origins and workers (`desktop/src-tauri/src/sourcebook_commands.rs:60-64`).

**To run on a normal profile against a real host:**
- Build `AddressPolicy{names:true, public:true}` in `fetcher.rs:100` (making the guard's public rules the real protection).
- Relax the origin validation at :96-98.
- Make `info().live` true (:111).
- Remove or replace the Headless check at `fetch.rs:90`.
- Call `install_fetch` on the installed startup path, not only the test path (`surreal_desktop_mode.rs:2188`).
- Update `start_served` (`sourcebook_commands.rs:63`).
- Update the WP-0367 tests that pin `live:false` (`gates/tests/wp0367_*.rs`, `host/tests/store_fetch*.rs`, `surreal_desktop_mode.rs:2890`).
- Decide on robots.txt (none exists today).

## 2. Capture sequence

- **Entry**: the `CapturePort` trait (`kernel/src/fetch_port.rs:148`), implemented by the host's `Capture` adapter (`host/src/fetch.rs:37-56`). It is called from the engine at `Acquisition::capture_picture` (`engine/src/surreal_trial_images.rs:996-1034`).
- **Input**: `CaptureInput{job_id, source_id, source_url, page_link, picture_link, bytes, scrape_id = sha256(bytes), type_hint}` (`kernel/src/fetch_port.rs:128`).
  - There is **no subject field**.
  - `event_id` exists on the row (`FetchedRow.event_id`, `crates/voxvulgi_adopt/src/fetched.rs:96`) but is never set (`row_of` at :287).
- **Steps**, all in `crates/voxvulgi_adopt/src/fetched.rs` (`place` :321 / `place_with` :326):
  - Disk stop.
  - `capture::picture_type`.
  - S1: `write_part_with` writes the part to `<data root>/.staging`. Helpers are in `crates/voxvulgi_handoff/src/capture.rs`: `STAGING_DIR` :24, `write_part` :178, `place_part` :212, `store_path` :98 (`<3 hex>/<hash>.<type>`), `remove_part` :244.
  - S3: known-hash check `known()` :214 using `KNOWN_SQL` :59 (`sb_item.hash` plus `library_item.file_status`). A known picture becomes a `fetch.second` line and `Captured::SecondFind`.
  - S4: `save_with_line` :301 writes the `fetch.capture` journal line and an `sb_fetched` row in state `pending`. The commit is `FETCH_COMMIT_SQL` :53; the table is `sb_fetched`, defined at :43. There is **no `sb_capture` table**; the table is `sb_fetched`.
  - S5: `place_part_with` hard-links the part to `<3 hex>/<hash>.<type>`.
- **Engine registration** happens in `Acquisition::finalize_guarded` (`surreal_trial_images.rs:857-899`). It creates `library_item`, `ingest_provenance` and `library_download_lineage`.
- **Settle**: S7/S8 `settle` :408 and `settle_plan` :393 write `item.hash` to `sb_item.hash` and set the row to `registered`. `refused` :432 handles the refusal path.
- **Single picture link: not callable today.**
  - `finalize_guarded` needs a running `download_image_batch` job (`RUNNING_IMAGE` :82, `Acquisition::new` :534) and a `media_source_identity` claim (`OWNED_IMAGE` :90).
  - `Acquisition` is `pub(crate)`.
  - A single picture would need a job, or a new engine function plus a host entry that builds `CaptureInput`.

## 3. Engine image crawler (`engine/src/image_batch.rs`, 2,618 lines)

- **Entry points**: `run_image_batch_download` :292 and `run_image_batch_download_tracked` :309. The latter calls `crawl` :449, a breadth-first queue over `start_urls` with `max_pages`.
  - Pagination: `is_next_link` :1600 (`rel=next`, next/older text markers, `?page=` / `&p=`).
  - Link discovery: `discover_links` :1690 (`link[href]`, `a[href]`, iframes; content links only if `follow_content_links`).
  - It has its own plain ureq agent (:473) for non-Sourcebook jobs; a Sourcebook job goes through `FetchPort`.
- **Image URL extraction**: `extract_image_candidates(&Html, page_url)` :1428 (private; uses the `scraper` crate).
  - `<img>`: `srcset` via `parse_srcset_best` :1027, plus `IMAGE_ATTRS` (:74: `src, data-src, data-original, data-full, data-lazy-src`).
  - Parent `<a>` and lone `<a>`: `ANCHOR_IMAGE_ATTRS` (:82: `href, data-src, data-original, data-full, data-image, data-url, data-lightbox, data-photo`).
  - `iframe/frame[src]`.
  - Filters: thumbnail, profile and noise.
- **Nested HTML extraction**: `extract_nested_image_urls` :2197 also scans `meta[content]/link[href]` whose property/name/rel contains "image" or "photo" (so `og:image` and `twitter:image`), plus a regex for absolute image URLs.
- **URL-rewrite-to-original rules exist but are hard-coded, not a table**:
  - `guess_fullsize_variants` :1104: strips `/thumb/`, `/thumbs/`, `/thumbnail(s)/`, `/cache/`, `/resized/`; `_thumb`/`-small` suffixes; `-NNNxNNN` suffixes; Pinterest sized bucket → `/originals/`; webp→jpg.
  - `strip_thumbnail_query_params` :1067 (keys `URL_QUERY_THUMB_KEYS` :92).
  - Scoring: `candidate_url_score` :1383, `prefer_downloaded_variant` :2155.
  - All of these are private `fn`s.

## 4. Command plumbing

- **Descriptor**: `CommandDescriptor{name, effect: Read|Write|Proof, max_input_bytes, summary}` (`kernel/src/command.rs:21`).
- **Tables**:
  - Main table: `crates/voxvulgi_sourcebook/src/commands.rs:11`.
  - Others: `voxvulgi_adopt::DESCRIPTORS`, `voxvulgi_calendar_io::DESCRIPTORS`, `voxvulgi_walks::DESCRIPTORS` (`walks/src/commands.rs:17`), `walks::AGENT_DESCRIPTORS` (`walks/src/agent.rs:31`), `voxvulgi_gates::DESCRIPTORS`.
  - All are chained in `host/src/registry.rs:14`.
- **Adding a command**:
  1. Add a descriptor to one table.
  2. Add a `match` arm in `registry::dispatch` (:53-125).
  3. Adjust the count asserts in the registry tests (:143, :189-190, :240).
- **Admission** (`registry::admit` :31): input size and object shape. Write commands need a UUID `operation_id` (:47). Proof commands are Headless-only (:22).
- **Capabilities**: `listed()` :26 hides writes unless `actions_enabled`. It feeds `sourcebook_commands::capabilities_for` (`desktop/src-tauri/src/sourcebook_commands.rs:161`), which becomes `"sourcebook_commands"` in GET /agent/capabilities (`surreal_desktop_bridge.rs:236`); fetch info is at :237.
- **Bridge gates**: `command_mutation_gate` (`surreal_desktop_bridge.rs:303`; writes refused when `actions_enabled` is false). Sourcebook routing is at :546-551 into `bridge_dispatch` (`sourcebook_commands.rs:188`), which passes the actor as `request.actor_id`.
- **Seats** (`desktop/src-tauri/src/agent_bridge_guard.rs`):
  - `SEAT_ALLOWED_COMMANDS = ["sourcebook.status", "sourcebook.lookup"]` at :777. It is pinned by a test at :1549 and listed in capabilities as `seat_commands` (bridge :217).
  - Limits: 2 calls/s and 60 calls/min per seat (`SeatLimiter` :871 / `admit` :889); 4 seats, 3 enabled at most.
  - `verify_seat` :936: the actor must equal the seat name (`actor_mismatch`). `command_credentials` :961 sets `actor_id = seat` and `actor_verified = true`.
  - Every request still needs a UUID `operation_id` and an actor (bridge :530-535).
- **No seat may call a write command today.** The allow-list holds only those two reads. Adding writes means extending :777 and its test; mechanically, seat calls already carry a verified actor and an operation id.
- **Example read descriptor** (`crates/voxvulgi_sourcebook/src/commands.rs:66`):
  `d("sourcebook.subject.get", Effect::Read, 1024, "A subject with its groups, members, note, linked sources and book counts: {subject_id}.")`
- **Example write descriptor** (`crates/voxvulgi_sourcebook/src/commands.rs:76`):
  `d("sourcebook.source.link", Effect::Write, 64*1024, "Link subscriptions to a subject by profile link, or unlink them; ...; operation_id required.")`
  Other write examples: `sourcebook.fetch.start` (`gates/src/commands.rs:9`) and `sourcebook.depth.check` (`walks/src/commands.rs:21`).

## 5. The vv client

- **Location**: `crates/vv` (bin vv, `src/main.rs`). It routes `doctor` and `sourcebook` to `agent::run` (`main.rs:271`).
- **Commands** (`agent.rs:13`, `HELP`):
  - `vv doctor [--root] [--seat]`
  - `vv sourcebook status [--for operator]`
  - `vv sourcebook lookup <source|subject|event|picture> <key>... [--service --url --subject --from --to --limit --cursor]`
  - The older `verify`, `rebuild` and `show` commands work on a safety-copy folder.
- **Invocation**: `cargo run --offline -p vv -- …` from `product/`.
- **How it finds things** (`client.rs`):
  - Seat: `--seat`, else env `VV_SEAT` (`find_seat` :75).
  - Data folder: `--root`, else `VOXVULGI_AGENT_HEADLESS_BASE_DIR`, else `%APPDATA%\com.voxvulgi.voxvulgi` (`find_root` :64).
  - Port: `<root>/agent_bridge_port.txt` (:96).
  - Key: read only from `<root>/agent_seats/<seat>.json` (schema `voxvulgi.agent_seat.v1`, :102).
  - App check: `check_app` :179. Then one HTTP exchange to 127.0.0.1 (:121).
- **Restrictions** (`crates/voxvulgi_kernel/tests/workspace_rules.rs:339-433`): only `client.rs` may use `TcpStream`; only the 127.0.0.1 host; no `process::Command`; no `ureq`.

## 6. Video side

- **yt-dlp**:
  - **There is no `ytsearch` anywhere.**
  - Metadata: `playlist_index::flat_metadata_args` (`engine/src/playlist_index.rs:92`: `--flat-playlist --skip-download --print-json`), used in `jobs.rs:7346` and run via `run_yt_dlp_metadata_batch_with` (`jobs.rs:7030`) → `run_yt_dlp_output_mode`.
  - `--dump-single-json` appears only in the engine compatibility probe (`download_engines.rs:277`).
  - Binary selection: `download_engines::select_packaged_engine` (:741). The process lifecycle is handled in `cmd.rs:439`.
- **ffmpeg/ffprobe** (`engine/src/ffmpeg.rs`):
  - `probe` :74 and `probe_with_cancel` :87 (ffprobe).
  - `generate_thumbnail(paths, input, out, ts)` :200 makes ONE frame (`-ss ts -frames:v 1`, scaled to 480 px).
  - Audio extract functions :259-423.
  - Binary resolution: `AppPaths::ffmpeg_cmd()` / `ffprobe_cmd()` (`engine/src/paths.rs:1125/1134`) use the managed bin path, else plain `ffmpeg`/`ffprobe` on PATH (not when managed offline). The process wrapper is `cmd::command`.
- **None exist** in product/ (searched for phash, ahash, dhash, laplacian, sharpness, img_hash, image_hasher, perceptual, face detection, `image::open`):
  - multi-frame extraction
  - sharpness measure
  - perceptual hash
  - face detection
- **Image decoding crates**:
  - Only `png = "0.17"` in `desktop/src-tauri/Cargo.toml:28` (used in `agent_snapshot.rs:69`).
  - The engine has `scraper 0.24` and `regex`; no image crate.
  - The Sourcebook workspace has none; its dependency lists are pinned by `workspace_rules.rs` `contract()`, so a new dependency needs a contract edit.
  - The offline cargo cache at `~/.cargo/registry/cache` already holds `image-0.25.10` and 0.25.9 (and 0.24.9), `image-webp-0.2.4`, `zune-jpeg-0.5.15`, `png-0.18.1` and 0.17.16, `gif-0.14.2`, `jpeg-decoder-0.3.2`, `imagesize-0.15.0`.
  - No vendor/ dir and no `.cargo/config.toml` under product/.

## 7. Library videos for a subscription

- **Mapping chain**:
  1. `sb_source_link{subject_id, source_key, linked}`
  2. `sb_source{source_key, service, profile_link}` (`crates/voxvulgi_subjects/src/rows.rs:285-286`)
  3. `matching_subscriptions(source, subs)` (`voxvulgi_subjects/src/sync.rs:144`) against `host/src/subjects.rs::subscriptions()` :53, which reads the engine's `desktop_{youtube,instagram,tiktok,image}_subscriptions`.
  4. `subscription_id`
  5. `archiver::members` (`voxvulgi_subjects/src/archiver.rs:61`, `MEMBERS_SQL` :21): `media_source_membership.source_subscription_id` → `media_source_identity(service__media_id).library_item_id`
  6. `library_item`
- **Library item fields** (`LibraryItem`, `engine/src/library.rs:321`): `id`/`vv_id`, `title`, `media_path`, `duration_ms`, `width`, `height`, `container`, `video_codec`, `thumbnail_path`, `file_status` ('available'), `created_at_ms`, `canonical_service`.
- **Upload date**: `archiver::upload_dates` :87 (`media_provider_metadata.published_at_ms` by key, or `provider_subscription_item.published_at_ms`). It is also stored as `sb_book_item.upload_at_ms` (`rows.rs:287`).
- **Available filter**: `archiver::available` :135. Book sync already walks this whole chain (`sync.rs:245-365`).

## 8. Size limits

- Enforced by tests in `crates/voxvulgi_kernel/tests/workspace_rules.rs`. No script does it.
  - `MAX_HOST_SRC_LINES = 4_450` :26 (raised from 4,400 by VV-0367-TD-054). Checked by `check_host_size` :313 and the tests at :578 and :796.
  - Every crate: 5,000 src lines (:22, :299).
  - voxvulgi_gates: 1,700 (`WP0367_GATES_MAX_SRC_LINES` :1104, :1206).
  - Also pinned: exact crate set of 15 crates; exact dependency lines (`contract()` :41); only the host names the engine; only gates names `ureq` (:1111).
- **Current counts** (wc -l of src):
  - voxvulgi_sourcebook_host: **4,434** (only 16 lines left).
  - voxvulgi_gates: **951**.
  - For comparison: voxvulgi_adopt 4,129; voxvulgi_sourcebook ≈ 4.4k src.

## 9. Jobs

- **Enqueue**: the host holds `store: Arc<SurrealTrial>` (`host/src/lib.rs:110`) and can call the engine's public enqueue methods directly.
  - The only Sourcebook precedent is `host.store.sourcebook_fetch_start(...)` (`fetch.rs:101` → `surreal_trial_images.rs:373`). It writes `job` and `trial_worker_ticket` rows; it requires `host.queue_runs` (set by `start_upkeep`, `host/src/lib.rs:216`).
  - The bridge's own `jobs_enqueue_*` commands go through the desktop `queue.workers` (e.g. `surreal_desktop_bridge.rs:801`), which the host cannot reach.
  - Sourcebook background "runs" (`host/src/runs.rs:15`) are threads, not queue jobs.
- **Polling**:
  - `jobs_list` and `jobs_detail` are bridge reads (`surreal_desktop_bridge.rs:14`, handlers :558-566), but token-only: seats cannot call them.
  - `sourcebook.run.status` (`registry.rs:94`) covers runs only, not engine jobs.
  - No Sourcebook command reads a fetch job's state today (`sb_image_source.last_job_id`, `sb_fetched` rows by job_id: index `idx_sb_fetched_job`, `adopt/src/fetched.rs:47`).

## Things that look missing for the toolbox

- Seat write permission: `SEAT_ALLOWED_COMMANDS` holds only two reads; no per-command seat rate or write budget.
- Live fetch: the guard policy is hard-coded to fixtures, start is Headless-only, and the installed startup never installs the Fetcher.
- Robots.txt handling.
- A single-URL page fetch command that returns picture links: the extractors in `image_batch.rs` are private and coupled to `crawl`/`Acquisition`.
- A single-picture capture path: engine registration requires a running image job and a claim. `CaptureInput` has no subject field, and `event_id` is never set.
- A rewrite-to-original rule table (today the rules are hard-coded in `guess_fullsize_variants`).
- A "known sites" / site-finding table: `sb_source` allows only the 4 subscription services or `x` out_of_reach (`subjects/src/plan.rs:489`).
- Any search: no `ytsearch` and no image search.
- Multi-frame extraction, sharpness, perceptual hash and face detection; no image crate in the engine or the Sourcebook crates (`image-0.25.10` is in the offline cache).
- A seat-callable job/fetch status read, and room in the host's 4,450-line budget (4,434 used).

</topic>
