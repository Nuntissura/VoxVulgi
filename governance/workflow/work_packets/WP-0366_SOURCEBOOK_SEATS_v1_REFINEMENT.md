---
file_id: wp-0366-sourcebook-seats-refinement
file_kind: refinement
updated_at: 2026-12-09
---

<topic id="scope" wp="WP-0366">

# Scope

Packet 10 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 10: "| 10 | 0366 | Seats with `status`, `lookup`; read client | Seat refused outside its list | 2, 6 |"). Thin order 0, 1, 2, 3, 8, 4, 5, 9, 6, 7 is done (df25be3); the operator said "start 10" on 2026-12-09. Needs WP-0358 (bridge hardening, DONE) and WP-0362 (calendar, DONE). Contract: `WP-0366_SOURCEBOOK_SEATS_v1.json` (decisions `D-2026-12-09-wp0366-*`); spec: `PRODUCT_SPEC.md` VV-0366-POLICY-001 to 025 and `TECHNICAL_DESIGN.md` VV-0366-TD-001 to 029, directly above the WP-0363 sections; mock-up: `governance/mockups/WP-0366/seats.html` (judged PASS by the lead from headless renders, with fixes applied; decision `D-2026-12-09-wp0366-mockup`). The independent contract review of 2026-12-09 (1 blocker, 7 majors, 20 minors) is applied; decision `D-2026-12-09-wp0366-review-1` lists each finding and its change. The recheck passed; its 11 minors are applied as `D-2026-12-09-wp0366-review-2`, and the lead confirmed the contract (`D-2026-12-09-wp0366-lead-confirm`): the microtasks may start.

What the packet does, for a reader with no context:

- WP-0358 built the parts of a seat that check a key (the key format `vvseat1.<seat>.<64 hex>`, the SHA-256 comparison, the actor rule) but left the seat list empty and the allow-list empty, so every seat key is refused today. This packet makes seats real.
- The operator makes up to 4 seats in Options > Diagnostics > Agent seats, at most 3 enabled. Each seat's key is written only into its own seat file `<app data>/agent_seats/<seat>.json`; VoxVulgi keeps only the key's SHA-256 in `<app data>/config/agent_seats.json`. Enable, Disable and New key; no delete.
- A seat reaches exactly two commands: `sourcebook.status` (counts only: subjects, events, how far VoxVulgi dug, items in books, out-of-reach sources, calls left) and `sourcebook.lookup` ("does VoxVulgi already know this source, subject, event or picture?"). Everything else is refused `not_permitted`.
- Each seat may make 2 calls a second and 60 a minute (exact sliding windows, no burst); over the limit the bridge answers 429 `too_many` with the limit and its reset time.
- The `vv` tool (packet 8's standalone safety-copy tool) gains a read client: `vv doctor`, `vv sourcebook status`, `vv sourcebook lookup`. It finds the app through `agent_bridge_port.txt`, reads the key from the seat file, talks only to 127.0.0.1, and maps every answer to the plan's eight errors.
- The manual gains topic 10 "For agents: words, quick start"; "Agents and the bridge" corrects its seat sentence.

Why: plan F17 gave seats the two read commands so they are not inert until packet 15; plan "Agents." says "from packet 10 an agent can read status". Packet 15 later adds tasks and hand-ins on the same seats.

Not this packet (11 to 15): tasks, `task.next`, `task.answer`, `suggest`, hand-ins, `sb_link`, per-day and per-answer limits, the reject-a-seat's-day button, `operation.get` for seats, the New tab, notifications; shipping `vv.exe` in the installer (operator question 1); any engine file, any kernel source, any manifest; any authority-text change (operator question 2).

Invariants: CLAUDE.md user data preservation (nothing deleted; the operator's app data only listed); database-first startup (VV-STARTUP-001: the seat list is read when the bridge starts, after database readiness); the bridge rules VV-BRIDGE-001 to 005 as adopted (VV-BRIDGE-004 stays true: a seat reaches only `seat_commands` and the GET routes); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no card (build_rules.md); credential-creating behaviour not agent-operable on the installed app (VV-BUILD-AGENT-005); the standing rule (no discard, overwrite or delete command); no branch; nothing committed until the operator asks.

Operator smoke at the next stop (added to the stop-1 list; stop 2 if stop 1 has run): in the installed app, (1) Options > Diagnostics > Agent seats: make agent-1 and see its seat file path (no key shown); (2) Disable, then Enable; (3) New key and confirm; (4) from the repo build, `vv doctor --seat agent-1` and `vv sourcebook status --seat agent-1 --for operator` against the open app; (5) disable agent-1 and see `vv` print `NOT_PERMITTED`.

</topic>

<topic id="current-state" wp="WP-0366">

# Current state (read 2026-12-09, `main` at df25be3, working tree clean)

## Seat machinery (WP-0358, `product/desktop/src-tauri/src/agent_bridge_guard.rs`)

- `parse_seat_key` (:756), `seat_key_sha256` (:766), `SeatRecord {seat, key_sha256, enabled, created_at_ms}` (:772), `SeatRegistry` with `empty()` and a test-only `with_seats` (:781 to :798), `verify_seat` (:803: parse, find, constant-time hash compare, enabled, actor rule), `seat_may_run` (:819), `command_credentials` (:826 to :847).
- `pub(crate) static PRODUCTION_SEATS: SeatRegistry = SeatRegistry::empty();` (:800): immutable, no mutators. `SEAT_ALLOWED_COMMANDS: &[&str] = &[]` (:746). Nothing creates, stores or loads seats; no code reads or writes `agent_seats/`.
- In the seat branch `command_credentials` leaves `seat_key` in the request object that reaches the handlers (:838 to :844). No handler writes it today; this packet removes it.
- Refusals are `{error, code}`; `rate_limited` (429, freeze routes) exists; there is no per-key limiter. `FreezeEventGate` (sliding 1,000 ms `VecDeque`, injectable clock) is the nearest pattern.
- `bridge_command` passes `&guard::PRODUCTION_SEATS` (`surreal_desktop_bridge.rs:497`); every `/agent/command` needs a UUID `operation_id` and an actor (:513 to :516; a seat's actor is its name).
- Capabilities: `seat_commands` = `[]`, `bridge_limits` without seat limits; pinned by `wp0358_capabilities_additions` and `wp0359_bridge_dispatch_after_manual_branch`.

## Profile root, files, Safe Mode

- The profile root is `AppPaths.base_dir`: the canonical app-data folder on the installed app, `VOXVULGI_AGENT_HEADLESS_BASE_DIR` on hidden launches (`surreal_desktop_mode.rs:2053` to `:2089`). `AppPaths::config_dir()` is `<base>/config` (`engine/src/paths.rs:415`). `voxvulgi_engine::persistence::atomic_write_text` (pub) writes a temp sibling and renames.
- Safe Mode at run time: `AppState.safe_mode_enabled` (refusal pattern `surreal_desktop_commands_job_types.rs:13` to `:14`). Hidden launches ignore the Safe Mode setting and always report `actions_enabled` true (WP-0365 O3, O4).
- The trace writer redacts keys containing password, passwd, token, secret, cookie, authorization, api_key, apikey, proxy, path, file, dir, root, url or command_line (`lib.rs:2288` to `:2310`); `seat_key`, `key_sha256` and `seat` are not redacted.
- Safety copy, restore and `vv rebuild` touch only fixed names (`journal_service.rs:19` to `:61`; `voxvulgi_journal/src/folder.rs:16`, `:73` to `:117`; `voxvulgi_restore/src/run.rs:85` to `:147`; `vv/src/main.rs:128` to `:187`): none would pick up `config/agent_seats.json` or `agent_seats/`.
- Gap: `diagnostics_trace_clear` (`lib.rs:7414` to `:7436`) empties the trace folder; its guard refuses only a folder holding `surrealkv`, `sqlite_backup`, `db` or `config`, so a trace folder set to `<root>/config` or `<root>/agent_seats` would lose seat files. Closed here for the seat files (open decision 12).

## Reads the two commands can use

- No `sourcebook.status` or `sourcebook.lookup` exists. Existing reads are mostly per subject or per source: `voxvulgi_subjects::reads::active_count`, `sources`, `links_of_source`, `subject_rows`, `book_counts`, `sources_in_state`; `voxvulgi_calendar::rows::event_rows`, `events_of_subject`, `placements_of_items`, `reads::item_flags`, `event_get_on`; `voxvulgi_walks::rows::cell_rows`, `walk_rows`, `reads::source_depths`, `out_of_reach`; `voxvulgi_adopt::rows::known_states`. Batched lookups need new SELECT statements to stay within 3 store requests.
- The scrape id is the picture's content SHA-256, stored as `sb_item.hash` (indexed). A picture's kind (picture or video) comes from the engine library's media path only.
- No process-wide read gate exists; Appendix E's "2 at once" is built into `calendar_page` (`PARALLEL_READS`).
- Registry: `all()` chains four descriptor tables; `dispatch` routes by prefix; `voxvulgi_walks::dispatch` refuses any name outside its own table before it slices by `"sourcebook.depth.".len()` (`commands.rs:48` to `:50`), and the host reaches it only on the `sourcebook.depth.` prefix (`registry.rs:62`); the new names get an exact route arm and their own table so the depth commands' pins and prefix route stay untouched (VV-0366-TD-014).
- Sizes: host 4,279 of 4,400; walks 2,082; vv 622; walks depends on kernel, annotations, subjects and calendar.

## vv and the frontend

- `vv` (`product/crates/vv`): `verify`, `rebuild`, `show`; no socket by rule, checked twice: `workspace_rules.rs:315` to `:350` (`check_vv_isolated`; a planted-violation test plants `std::net` in `src/net.rs`) and `vv/tests/cli.rs:275` to `:286` (every `src` file, needles `std::net` and `TcpStream` among them); VV-0364-TD-027.
- Earlier tests this packet must touch (review-1 B1, read at df25be3): `agent_bridge_guard.rs:1410` to `:1465` (`PRODUCTION_SEATS` and four-argument `command_credentials` calls), `surreal_desktop_bridge.rs:1216`, `:1219`, `:1243` to `:1254`, `:1367`, `surreal_desktop_bridge_manual.rs:538`, the host's `tests/wp0363_registry.rs:27` to `:37` (the walks table last; 33, 35, 68), `tests/store_calendar.rs:145` (a slice that assumes the walks table is last), `:159`, `:161`, `tests/store_adopt.rs:181`, `:198`, `tests/store_subjects.rs:18` to `:20`, `src/registry.rs:187`, `:188`, `:238`, and `vv/tests/cli.rs:279`. The contract's decision earlier-tests names each new line.
- Options: `OptionsPage.tsx` (CRLF) holds the Diagnostics module (:5164 to :5226) with `<SafetyCopyPanel>` (:5206); a panel component needs no Options registry entry (WP-0364 precedent); there is no "?" help pattern in Options (the `voxvulgi-open-manual` event opens the manual module).
- The isolated-headless probe (`adoptApi.ts:110` to `:146`) and the omitted action id (`BroughtInTab.tsx:679` to `:680`) are the WP-0365 pattern for controls agents may press only on test profiles.
- Manual: 41 topics, CRLF; "Safety copy and Facial folder" is pinned last by six tests; "Colours" follows "Bringing in an old job"; the new topic fits between "Colours" and "Safety copy and Facial folder". "Agents and the bridge" says "no seat exists until WP-0366 creates seats, so every seat key is refused for now"; `tests/wp0358BridgeDocs.test.ts` checks only that the topic holds "seat".

## Asset repository

Lead asset-catalog check for WP-0366, 2026-12-09, read-only. Origin `https://github.com/Nuntissura/assets.git` HEAD -> `refs/heads/codex/handpick` at b7d5df7 (`git ls-remote --symref origin HEAD`), unchanged since the WP-0363 check; the read-only copy made then (scratchpad wp0363/assets_ro/repo, HEAD b7d5df7) was searched with `git show HEAD:assets-index.yaml` and `git grep`. The local clone `D:/Projects/LLM projects/.assets/assets` was not written or fetched. The inventory lists 87 ids. By behaviour (scoped access keys or seats, key hashing and verification, per-client rate limits, allow-listed command dispatch, local loopback API authentication, verified actors and receipts, a read client): no asset owns any of it. `git grep` hits for key/limit/permission words are provider-specific (rss providers' API pacing, Ferric_Forager's transport policy and its no-API-key guard WP-FF-016, a secret scanner in fforager-xtask) or unrelated (Kumihimo eframe backend, recovery protocol). Nearest helper: HANDSHAKE-CANONICAL-JSON-ASSET-001 ("Canonical JSON byte encoding and SHA-256 helpers"); VoxVulgi already hashes seat keys in `agent_bridge_guard.rs` (WP-0358) and needs no canonical JSON here, so nothing is adopted and no dependency is added. The seat machinery is VoxVulgi host policy (credentials, storage, bridge), which GLOBAL-ASSETS-003 keeps in the host. If a second app needs scoped local-agent seats, the guard moves to an asset then.

</topic>

<topic id="research" wp="WP-0366">

# Research basis

## Sources checked

Field research of 2026-12-09 (`03_field_research.md` in the lead's scratch folder; web pages fetched or marked search-summary there):

- Scoped keys: GitHub token formats (typed prefix, checksum; github.blog engineering post), GitHub fine-grained token docs (names, expiry, removal after a year unused), Stripe restricted keys (Read/Write/None per resource, shown once, "use RAK permissions to limit what an agent can do", one key per service), OpenAI key permissions (search summary), Supabase key layout (search summary).
- Key storage: API-key hashing write-ups and the OWASP password guidance by contrast (search summary): a random key of 128 bits or more can be stored as one SHA-256; slow hashes protect guessable passwords. Rust `subtle` constant-time compare (search summary).
- Rate limits: `governor` 0.10.4 docs (GCRA; burst equals the quota by default; `allow_burst`), brandur.org on GCRA, fixed versus sliding windows (search summary), `draft-ietf-httpapi-ratelimit-headers-12` (`RateLimit-Policy`, `Retry-After` precedence, `quota-exceeded`), RFC 9457 problem details.
- Local agents: MCP authorization spec 2026-07-28 and its security best practices (credentials from the environment for local clients; no token in a URL; 403 `insufficient_scope`; DNS rebinding; no wildcard scopes), Simon Willison's "lethal trifecta", the OWASP LLM Top 10 2026 through the CSA article (LLM01 prompt injection, LLM03 excessive agency), the Ollama DNS-rebinding advisory and the Jupyter origin-regex bypass (search summary), Obsidian Local REST API, Home Assistant tokens, 1Password CLI, Docker's TCP daemon (search summary).
- Read APIs: Hydrus client API docs and source at f1f0f22 (`ClientAPI.py`, `ClientLocalServerCore.py`, `ClientLocalServerResources.py`: per-program 64-hex keys with 14 permissions, `permits_everything` defaulting to true, plaintext key storage, a dict lookup instead of a constant-time compare; `/add_urls/get_url_files` with `normalised_url` and statuses not-in-db / in-db / deleted; `/get_files/file_metadata` that keeps request order and never creates ids), szurubooru API (`enabled`, `lastUsageTime` on tokens; `exactPost` or null), gallery-dl's download archive (search summary).

## Patterns taken

- One named key per agent with its own permission set (Stripe, Hydrus, GitHub): four named seats.
- Show the secret never in the window, store only a digest; SHA-256 of the whole key, compared in constant time (already WP-0358's verifier).
- Typed prefix and version in the key (`vvseat1.`), already WP-0358's format.
- Default deny, a closed allow-list in code, no wildcard (Stripe starts at zero; MCP bans `*`; Hydrus `permits_everything` is the anti-pattern).
- A refusal that names what is missing (`not_permitted` points at `seat_commands`; the limit refusal names the limit and its reset).
- Disable without delete; last-call time (szurubooru, GitHub).
- An exact sliding-window log for small strict limits; refused calls not counted (governor's own `check` consumes only on success).
- 429 with `Retry-After` and a body naming the violated policy (ratelimit-headers draft, RFC 9457 extension members); the JSON body is the contract, headers beyond `Retry-After` are not added while the draft is not final.
- Lookups that never create records, keep request order and mark unknowns explicitly, returning the normalised key that was matched (Hydrus `normalised_url`, `file_id: null`, ordered metadata).
- No local paths to a read-only key (Hydrus separates "See Local Paths").
- Exact Host and Origin matching on the seat path (the existing VV-BRIDGE-002 checks).
- Credentials for a local client from a file the operator controls, never in a URL or on a command line (MCP for local clients; the process-list risk of arguments).

## Rejected options

- `governor` quotas (`per_second(2)` plus `per_minute(60)`): their default bursts admit about 119 calls in the first minute (derivation, not run); with `allow_burst(1)` the limit becomes 1 a second. Both break the plan's sentence.
- Fixed calendar windows: up to 4 calls in a millisecond across a second edge and 120 across a minute edge. Sliding-window counters: overshoot by design.
- Counting refused calls: a retry loop would keep a seat locked; the reset time would lie.
- A slow hash (bcrypt, Argon2) or an HMAC pepper in the same folder: no gain for 244-bit random keys under the honest limit.
- Plaintext keys in VoxVulgi's record (Hydrus), keys in a query string, keys as `vv` arguments or environment variables.
- The allow-list or permissions in the seat file: a same-user program or an injected instruction could widen a seat by editing a file.
- Session keys derived from seat keys (Hydrus): a second secret and an expiry path for no gain on loopback.
- Store-held seat records (an `sb_meta` record or an `sb_seat` table): the credential step would wait on the store, add a schema or typed-strings surface and host lines; a file in the profile's config folder is the bridge token's own trust zone.
- An HTTP client crate in `vv` (reqwest, ureq): the operator's "no large crates"; a 1-request HTTP/1.1 exchange to loopback needs about 100 lines of std.
- A new crate or a second binary for the client: breaks the 14-crate pins or splits the tool the plan names (`vv`).
- Giving seats the existing reads (`sourcebook.depth.*`, `sourcebook.calendar.*`, gallery reads): their answers carry paths and note text and they are not batched; one place (`lookup`) enforces the row cap and the privacy rules.
- A `Delete` button with confirm (field proposal K4): the gallery rule "no delete" and the standing rule; Disable retires a seat.
- Showing the key once in the window (field proposal K4, Stripe): the seat file is the hand-over to `vv`, so the key never needs to pass through the screen, the clipboard or the operator's hands.

## Selected approach

The contract's decisions: a VoxVulgi-owned seat list file under the profile's `config/` and spec-format seat files; a shared `RwLock` registry loaded at bridge start; verify, then an exact per-seat sliding log, then the two-name allow-list; `too_many` beside `rate_limited`; two batched read commands in a new `voxvulgi_walks` module with their own descriptor table and an exact host route; a `std::net` loopback client in one `vv` module with the eight-error table; an Options panel in the Diagnostics module with agent ids only on isolated profiles; manual topic 10. It is field-aligned (named scoped keys, digest storage, default deny, exact limits, lookups that never create) and project-appropriate (it reuses WP-0358's verifier, the bridge's refusal machinery, the existing read functions and row types, the WP-0365 isolated-profile pattern, and adds no crate or dependency).

## Validation plan

Unit tests with injected clocks, registries, writers and read gates (src-tauri, walks), a fake store of its own and a counting port in the walks test plus pinned-server store tests in the host, an in-process fake bridge for `vv` with a planted `agent_bridge.json` listener, jsdom tests for the panel and manual at 800x600 and 1280x800, every frontend test that reads an edited file; then the governed core build at 0.2.1 and hidden-app proofs P01 to P12 on isolated profiles with seeds written first and independent reads (contract MT-05 `proof_items`), including the generated "refused outside its list" run (manual mutations included, paced inside the limit), the limiter timing on a quiet seat, the budgets and 3 seats at 60 calls a minute for 3 minutes on the large profile S with the window-live checks, the key search, restore and rollback; seeds written by an agent other than the implementers and read by the lead.

</topic>

<topic id="red-team" wp="WP-0366">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| A seat reaches more than two commands | A later packet adds a Read-marked command that cancels or reveals paths and a prefix or effect-based allow-list lets seats call it | Exact two-name list in code, no prefix or effect match; test that `run.cancel`, `operation.cancel`, `operation.get`, `depth.event` and an underscore command are refused; the app-boundary list generated from capabilities (A07, A22) |
| The limiter admits more than 2 a second or 60 a minute | A token-bucket or fixed-window implementation bursts at an edge | Exact sliding log with the edge table and injected clocks; app-boundary timing (A08, A09) |
| A retry loop locks a seat forever | Refused calls are counted, so the reset moves with every retry | Refused calls change nothing; two refusals name the same `reset_at_ms` (A08, A09) |
| A key leaks | `seat_key` reaches a handler, a trace row (not redacted by name), a receipt or `vv`'s error output | Key dropped from the request after admission; rows built field by field; no key field in window types; `vv` prints no key on any path; grep of every output for each key and hash (A07, A21, A25) |
| An old key keeps working | New key writes the file but the registry is cached, or a request already parsed still passes | Registry updated under the write guard after the file write; verifier reads under the read guard; two-thread test; app-boundary New key check (A03, A23) |
| A damaged seat list widens access or is lost | A malformed file is read as "no checks" or is overwritten by the next make | `unreadable` state refuses every key and every change; file byte-equal after a refused change (A01) |
| A restore brings back an old key | Seats travel in the safety copy | Seats are not journaled; source test keeps `agent_seats` out of journal, restore, host and `vv`; P08 restore check (A05) |
| A trace-folder clear deletes seat files | The trace setting points at `config/` or `agent_seats/` | Guard line refuses both (A05) |
| Agents make their own seats on the operator's app | A seat control is agent-operable on the installed profile | Action ids only on isolated profiles; no bridge command for seat changes; main-window-only commands (A06) |
| Lookup used to enumerate or exfiltrate the library | 60 calls a minute of 100 keys, or a range walk, returns paths or notes | No path, note text or proposed rows; withheld for hidden or removed; hidden-in-book omitted; field scan (A15, A16) |
| Lookup or status changes data | A read path creates a record (Hydrus `create_new_file_ids`) or a new statement writes | SELECT-only source test; counting port sees no write; exact route arm and separate descriptor table; row hashes before and after (A16, A17, A40) |
| Agent reads starve the window | 3 seats at their limit with 100-key lookups slow the Calendar or freeze the WebView | 3 store requests per call, 2 agent reads at once, 120 KiB cap; 3-minute load proof with health, `worker_alive` and the 150 ms page budget (A17, A26) |
| `vv` talks to the wrong host or reads the token | A DNS name, a proxy setting or a fallback to `agent_bridge.json` | Literal 127.0.0.1 only; source rule forbids other hosts, `agent_bridge.json`, `bridge_token`, listeners; the fake-bridge test records the Host header; a directory named `agent_bridge.json` in the test root (A18, A19, A21) |
| `vv` hangs on a stale port | The app crashed and the port is reused or silent | 3 s health probe before any command; APP_NOT_READY within 4 s (A19) |
| A seat call skips the Host and Origin checks | The seat path is checked before the transport checks | Transport checks unchanged and earlier; app-boundary refusal with the limiter log unchanged (A24) |
| The Options section breaks the window | A long path or four rows force sideways scrolling at 800x600 | Path wraps, buttons wrap; jsdom rule test; hidden-app scrollWidth check and snapshots judged against the mock-up (A27) |
| Earlier tests are changed beyond counts | A packet quietly rewrites a WP-0358 assertion | Only the lines of decision earlier-tests; before and after name lists; diff review (A39) |
| Real data is changed | A proof launches the app on a copy of the live store and the engine rewrites rows or starts the queue | Default: a read-only store test on a copy of the copy; the app run only after proof that the queue starts paused (A38; open decision 9) |
| A seat change is half-made | Make or New key writes the seat file, then the list write fails, and the window says nothing changed | Order seat file, list, registry; codes `write_failed`, `seat_not_made`, `key_not_saved` with true sentences; fault-injection test per step (A03) |
| A window change overwrites an unread list | A make runs before the list was loaded and writes a one-seat list over three seats | State `not_loaded`; every window command loads first; test with a pre-existing 3-seat list (A01) |
| A damaged list needs a restart to recover | The operator moves the file aside as told but every change is still refused | Status re-reads an unreadable list read only; the next poll gives `missing` (A01) |
| Proofs break on the limit they prove | One seat sends 169 refused commands or a timed burst after other calls and meets `too_many` | Named seats, 61 s quiet before timed runs, at most one call per 1,050 ms per seat otherwise, retries recorded (A09, A22) |
| A read blows its request budget | A range over a busy subject calls a chunking helper and makes 4 or more requests | One `port.read` per request, no chunking function, bounded ids, counting port at the largest inputs (A17) |
| Status saturates the store | Three seats call status every second on 20,000 items | 5 s shared status counts, row-limited R2, budgets on S (A11, A43) |
| Earlier tests block the work | A microtask meets a red pin in a file it may not touch | Every touched earlier line named in decision earlier-tests and in files_edit; a repo-wide grep before editing (A39) |
| Startup order regresses | The seat load makes a store request before database readiness | Seat list is a file read inside `spawn_agent_bridge`; no store request; source test and the earlier order tests (A31) |

</topic>

<topic id="open-decisions" wp="WP-0366">

# Open decisions (defaults used until the lead or operator says otherwise)

Operator questions first.

1. Ship `vv.exe` in the offline installer, so agents can use the read client without the repo build? Default: not now; agents run the repo build's `vv.exe` against the installed app. Alternative: an installer change under `offline-installer-runtime/GUIDE.md` in its own packet.
2. Update the "none until WP-0366" wording in CLAUDE.md, AGENTS.md, build_rules.md and PROJECT_CODEX.md? Default: not now; the manual and `/agent/capabilities` say seats exist and VV-BRIDGE-004 stays true. Alternative: change all four files and WP-0358's `interface.rule_text` together with `tests/wp0358BridgeDocs.test.ts`.
3. Seats are made only in the window on your real app; agents can make them only on test profiles. Default: yes. Alternative: let the full bridge token make seats on the installed app (needs an explicit authorization under VV-BUILD-AGENT-005).

For the lead:

4. Seat file and key format follow VV-0358-TD-012 (`schema`, `seat_key`; two UUID v4 forms), not lead directive L3 (`format`, `key`; 32 raw bytes); the record keeps TD-012's four fields (no `key_changed_at_ms`). Default: the spec. Alternative: L3's forms, amending TD-012 and adding a windows-sys feature.
5. Status counts items of every kind, not pictures. Default: items. Alternative: pictures with a fourth store request.
6. Settled by the lead (decision withheld): a picture hidden everywhere or removed answers `{known: true, withheld: true}`; lookup exists so an agent does not hand in what VoxVulgi already has, and "known" without detail reveals nothing hidden.
7. Placement in `voxvulgi_walks` (target 2,700 lines) with at most 12 host lines and no host split first. Default: as written. Alternative: split the host first and place the reads there.
8. Manual topic up to 600 words. Default: 600. Alternative: 400 with a shorter error table.
9. Real data through a read-only store test on a copy of the copy, not `vv` against a hidden app on it. Default: the store test. Alternative: the app run after proof that the copied store starts with its queue paused.
10. Batched SELECT statements beside the existing reads (L8 said existing reads only). Default: as written.
11. Agent reads get their own cap of 2 at once (no process-wide gate exists). Default: as written.
12. The trace-folder clear guard gains the seat files. Default: fix here. Alternative: record and leave.

</topic>
