---
file_id: sourcing-manager-planning-20261203-round-1-critique-red-team
file_kind: critique
updated_at: 2026-12-03
round: 1
target: round_1/SYNTHESIS.md (draft_v1)
authority: none (planning input)
method: read brief, synthesis, digests 02/03/06, parts of runtime_reliability.md and workflow.md; read-only greps in VoxVulgi source; one volume listing; no build, launch, script or credential file
---

<topic id="top-twelve" summary="The 12 most serious problems, ranked">

# 1. The twelve most serious problems

**1. "Dug" measures activity, not coverage, and the agent controls its inputs. Critical.**
Scenario: a lazy agent closes a cell without digging. (a) The family roster holds one source, so "every active source walked" is true at once; through `registry.upsert` it can also file a fansite as `aggregator`, mark a source inactive, narrow the event window or drop aliases (fewer required queries). (b) It dismisses every lead as `wrong_or_noisy`. (c) Three tiny or repeated probes return 0% new: saturated. (d) A soft-blocked search engine returns empty pages: three empty probes, `nothing_found`. (e) A proposed site profile whose listing pattern ends on page 1 gives `enumerated_all`. (f) Capped listings (account timelines, search result caps) "end" early. VV measured the requests; it merely accepted roster, family, window, aliases, dismissals and the end pattern.
Fix: any write that lowers an obligation is a proposal (operator tick, or VV's own repeated evidence). Saturation needs three distinct required routes, each with a minimum result count. Every search session carries a known-positive control query; a failed control is `blocked`, never "empty". `nothing_found` and `listing_capped` are their own states, never `dug`.
Owner: workflow + agent_tooling.

**2. Rule times budgets equals months; honest agents never close a cell. Critical.**
My arithmetic, assumptions stated: 456 events x 8 families = 3,648 cells per subject. The query plan is "aliases x event name x date strings x languages" (`workflow.md:81`). At a modest 12 queries per cell in 4 search-using families: about 21,900 queries; at 300 a day per engine that is about 73 days for one subject on one engine, before blind checks and four dig windows per new event. Thin flags fire almost everywhere, because "expected" comes from medians of job 0007, the shallow job. The Flow hold at 2,000 unreviewed stills trips on the first fansite sweep (0007 already holds 10,285 photos). Result: a sea of `partial`, a standing `review_backlog` hold, a Today strip full of waivers. Paperwork returns through the operator's door.
Fix: round 2 publishes a throughput model per subject (cells, requests, days at shipped budgets). Cap required queries per cell to the top N recipes by measured yield. Replace binary `dug` with depth levels (swept, searched, checked) so progress is honest and visible. Expected yield starts from an operator ceiling per event kind. The backlog hold stops dig orders only; sweeps and catch-up continue.
Owner: workflow + runtime_reliability.

**3. Agents are the clock for work that needs no judgement. High.**
Sweep and required recipes are mechanical: VV renders, fetches, paces and counts. Yet nothing runs unless an agent calls `next` and waits. Paced walks last hours to days; agent sessions do not. Orders held on one blocked host fill "2 per agent, 4 per subject", so agents get `NO_WORK` while other families are free. Depth again depends on agent stamina, the R5 failure.
Fix: VV schedules sweeps and required recipes itself once the operator presses dig. Agents receive judgement orders only: find sources, propose profiles, sort leads, read sheets, second passes. A held order releases its slot and keeps its cursor.
Owner: workflow + agent_tooling + architecture_delivery.

**4. Account and home-IP risk is understated to the operator. Critical.**
- X sign-in is new, X was the best source, and the fetch tool drives X with the operator's session. Instagram likewise. The platform answer can be a lock or permanent suspension; question 5 says "limit". No question asks which account.
- The existing YouTube, Instagram and TikTok lanes do not pass the new gate (gap 19, T5 open), so the "shared account budget" does not exist yet. A YouTube flag on the home IP would also break the existing archive lanes.
- 300 search queries a day from the home IP can put challenge pages on the household's normal browsing. Not told.
- "-10% after 200 clean requests" speeds up by itself; id-range and numbered-file probing produce 404 storms.
Fix: question 5 in plain words (lock or suspension possible; which account; default no signed-in fetching per platform until the operator says yes). WP-0364 to 0367 depend on T5. No automatic speed-up on signed-in hosts. 404 rate is a block signal. Drop id-range probing from the first version.
Owner: acquisition + runtime_reliability.

**5. Database loss: the recovery story misses what is irreplaceable. Critical.**
The mapping export covers hash to subject, event, source. It does not cover notes, tags, the calendar (now master), coverage or favourites. A nightly full export of 2.4 M+ rows is a timed table scan, which the plan's own timer list forbids. Sourcebook shares one database store with the whole app: no size estimate exists; a store that opens slower than the 45 s start timeout, or corrupts, also takes the video archives down. If VV will not start, the operator holds 572 GB of hash names and nothing to browse with.
Fix: the single writer copies every committed batch to an append-only journal file (daily segments) outside the database volume. A standalone `vv` subcommand rebuilds a readable hard-link tree from the journal alone, with no database and no app. The restore drill is a Milestone A exit gate, before any file gets an opaque name. Round 2 decides on measurements (3 M-row profile copy: size, cold start, legacy lane latency) whether Sourcebook gets its own store folder.
Owner: data_model + runtime_reliability + architecture_delivery.

**6. D4 breaks the vault's own contract. High. Checked.**
The timeline skill says: append to `planned-events.jsonl`, "never rewrite prior facts"; one coordinator is the only writer of canonical facts through a locked append call; only generated regions of `Timeline.md` change; sources go through Facial's ledger. VV "rewriting the four files" adds a third writer and ends append-only. WP-0358 schedules the rewrite before T4 (file shapes) is answered.
Fix: Milestone A imports read-only. VV's events go out as proposals through the existing append call, or into a VV-owned export folder. Switching master is a later packet, after a lossless round trip on a copy and an explicit yes.
Owner: data_model + workflow.

**7. One all-powerful token on the operator's real profile. High.**
D5 puts three agents on the live app. The bridge has one token, and that token also serves `instagram_subscriptions_delete`, `tiktok_subscriptions_delete` and `jobs.purge_terminal_history` (checked). Actor is self-declared (`VV_ACTOR`): one agent can be both passes of a blind check and can shed its miss record. `adopt` takes a folder and `registry.upsert` takes a file, so VV reads any local path for a token holder. `navigate` and `ui_action` move the page under the operator. Work stops silently when VV is closed; agents cannot start it quietly.
Fix: operator-issued token per agent, scoped to `sourcebook.*` and `annotations.*`, actor bound to the token. Operator-only class: adopt, physical move, repairs, budgets, dials, requirement tables. Path inputs confined to one inbox folder. No agent navigation on the live profile. Background or tray mode is a product and policy decision to put to the operator.
Owner: agent_tooling + architecture_delivery.

**8. Runtime: shared mutex, one lane, an orphan window. High.**
- The writer takes the legacy process-wide `writes` mutex per batch (`runtime_reliability.md:68`; the synthesis omits this). At two commits a second, legacy claim, finish, cancel and queue pause wait behind Sourcebook. This is what starves the UI.
- One lane for walks, fetches, frames, hashing, bulk tagging: a two-day walk holds a slot while an "I found this" URL waits. A job sleeping through a 6 h cooldown holds a thread.
- Crash after the move into the store and before the commit: a file under a hash name with no row. Recovery is "never a folder scan", so it stays invisible for ever. The synthesis says "file work first, then the database" and lost the `staged` row the runtime report relies on.
- If the writer thread dies, every tool call and operator edit hangs. Note text queued but not committed is lost while the UI shows it.
Fix: measure mutex wait in the spike and cap hold time; job classes with their own budgets; waiting jobs park as a row with a wake time; intent row before file work; a re-fetch adopts an existing hash file; the small local staging folder may be listed at startup; supervised writer; "saved" appears only after commit.
Owner: runtime_reliability.

**9. Migration assumes files hold still and are all pictures. High.**
The digest accounts for about 4,100 accepted files, 656 small ones and 174,995 frames plus review copies; the rest of 2.4 M is unexplained by anyone. A hashing pass that "drops no image" registers contact sheets, review copies and derived files. The same bytes at several paths need several locations per item (not in the data model). In job 0007 the operator rejects by moving files into `operator_rejects/`, so registered paths go stale on day one.
Fix: D: is NTFS with 3.6 TB free (checked). Adopt by hard-linking each original into the opaque store at registration: no move, no undo journal, old tree untouched and removable later. The dry run shows a folder-class map (original, copy, derived, ignore) with counts for the operator to approve. The old job is marked frozen.
Owner: data_model + runtime_reliability.

**10. The Facial hand-off has holes. High.**
- A view folder becomes a Facial workspace: `.facial/` state (review ledger, notes) is created per view and dies with it.
- Requests dropped into Facial's command folder are only drained by `facial-cli run-queue`; nobody runs it.
- Reading notes and tags back needs `media_meta_*`, which errors while the Facial window is open (job 0007 holds exactly such an error receipt).
- Hard links share bytes: a tool that edits in place changes store content under a hash name; five re-hashes a day never notice.
- Hard links need one NTFS volume; this machine also has an exFAT disk and an SMB share (checked). No question asks where the store lives.
- An identity gate over 20,000 files is hours of full CPU.
Fix: one long-lived Facial workspace per subject under the store root; VV runs `facial-cli` as a gated low-priority child; decisions come back from review session files; a size-and-time check of the view at teardown; one operator question on store location.
Owner: architecture_delivery + data_model.

**11. R7 is quietly weakened. Medium-high.**
The mapping export "beside the store" and the hand-off list files put the link back next to the files. The existing 572 GB keeps its names until an optional last packet. Videos keep channel and title names. Nobody asked who must not be able to make the link.
Fix: one plain question (default: "someone browsing the disk or NAS"). Journal and mapping live with app data or a backup root, never the store root. Hand-off lists stay inside workspace state. Adoption by hard link gives opaque names in Milestone A.
Owner: data_model.

**12. Fetch-on-request and stored sessions. High.**
- Leads are URLs from scraped pages and agents. The crawler has no private-address guard today (checked), so NAS or router pages are reachable and their content returns to the agent. Scraped text can also instruct the agent.
- Signed-in cookies must never follow a redirect to another host; the child tool needs a cookie file and keeps its own cache.
- No OS encryption call exists in product source (checked): saved sessions are presumably plain text at rest.
- `csp: null` (checked), while the page will render scraped captions.
- No Origin or Host check found on the bridge; token-less POST routes exist.
Fix: the network gate refuses loopback, private and link-local addresses after name resolution and on every redirect hop; cookies bound to profile hosts; per-run temporary cookie copy, tool cache off; OS-protected session storage as its own packet; a content policy before WP-0359; Origin check and token on every POST; leads from page text are marked untrusted and never join the roster by themselves.
Owner: runtime_reliability + agent_tooling.

</topic>

<topic id="smaller-issues" summary="Smaller issues, including requirements weakened or reinterpreted">

# 2. Smaller issues

Requirements dropped, weakened or reinterpreted:

- **R4**: "calendar first" became "map to a floor, then sweep". Sound, but absent from the one-page summary and the question pool; the operator said the calendar idea stays.
- **R13**: "headless" was redefined as "the live app, no window use". VV must then always be open.
- **R17**: the "dire" Media Library revamp is the last packet of sixteen.
- **R6**: no packet links existing YouTube, Instagram or TikTok subscriptions to subjects and sources; "works together" rests on T5 and T12.
- **R2**: the CUI Studio hand-off is undesigned. **R12**: the ten-event replay is not run.

Design:

- Blind-check maths assumes independent passes. Same model, same VV recipes and VV de-duplication make passes correlated, so completeness is overstated. Use different routes and drop the number. It also needs per-probe URL sets, not counts (row volume).
- Items land "by post date", but fansites post full sets weeks or months later. Parse the date in the post text first.
- Lease expiry is checked only in the next claim: `working` cells look stuck when no agent calls. Compute at read time.
- Arbitrary filter combinations and "select all N" need counts, unproven at 3 M rows; the spike must gate the WP-0359 design.
- Perceptual distance 6 groups burst shots; "superseded" needs a stricter rule.
- "150 kept per video" contradicts "150 to 400 per video hour".
- File extension must come from content, or the same bytes get two names.
- Thumbnails: "parallel tree in the store" against "local cache"; 2.4 M tiles is tens of GB (my estimate).
- C: has 183 GB free of 7,451 GB (2.5%, checked). A "max(10 GB, 5%)" guard would hold for ever there; staging, database and thumbnails all land on C:.
- Host counters flushed after the fact: a crash loop can exceed daily caps.
- Daily re-fetch of a random dug cell spends block budget on ceremony.
- WP-0357 is sized M but holds workspace, store port, registry, executor, writer, receipts, Subjects, client and manual stub.
- The existing lane loop wakes every 1 s; the plan promises a 30 s tick.
- The runtime report cites "SurrealDB 4.0" retry behaviour; VV's pinned version is not stated.

</topic>

<topic id="claims-checked" summary="Claims verified now, and load-bearing claims still open with the cheapest check">

# 3. Claims I checked

| Claim | Result | Evidence |
|---|---|---|
| Hidden start on the standard data folder is refused (D5) | Confirmed | project `CLAUDE.md`, Headless Agent Bridge |
| Spec mandates list-first | Confirmed | `PRODUCT_SPEC.md:674` |
| Token reaches destructive legacy commands | Confirmed | `surreal_desktop_bridge.rs:36`, `surreal_desktop_bridge_manual.rs:25` |
| Crawler guards private addresses | No guard found; redirects off at `image_batch.rs:313`; cookie sent as a header at `:2035` | grep |
| Sessions protected by the OS | No `CryptProtectData` or DPAPI in product `*.rs` / `*.toml`; cookie files not opened | grep |
| WebView content policy | `csp: null`; asset protocol on, empty static scope; main window created `visible: false` (minimised start plausible, unproven) | `tauri.conf.json:16-30` |
| Bridge checks Origin or Host | No match in `lib.rs` or `surreal_desktop_bridge.rs` | grep only |
| Hard links possible | D: NTFS, 14.9 TB, 3,619 GB free (job 0007 is on D: per digest); F: exFAT (impossible); Z: is an SMB share (unproven) | volume listing |
| Vault may be rewritten (D4) | Contradicted: append-only, single writer, generated regions only | timeline skill `SKILL.md:36, 38, 45` |
| Writer and legacy mutex | Writer takes the legacy mutex per batch | `runtime_reliability.md:68` |
| Several locations per item | Not found in `data_model.md` | grep |
| Arithmetic | 4,096 folders, about 590 files each: correct. 23 x 28 / 9 = 72: correct. `LibraryPage.tsx` 7,038 non-blank lines, consistent with 7,319 | computed |

Still open and load-bearing, with the cheapest check:

- What the 2.4 M files are: one bounded count per top-level folder, or Facial's WP-079 manifest.
- Pinned SurrealDB version and conflict retry: read the version pin.
- Count and filter speed, database size and cold start at 3 M rows: one spike on a profile copy.
- Hard links on the SMB share: one test link in a scratch folder, with the operator's yes.
- Whether `FACIAL_WORKSPACE_ROOT` leaves a running Facial window alone: one `get_state` before and after.
- Whether the enumerate-only child tool honours pacing flags and how far account listings reach: its documentation, then a fixture run.
- Existing database backup in VV: NOT_INSPECTED.

</topic>

<topic id="what-i-would-cut" summary="What to remove or defer">

# 4. What I would cut

- The audit hash chain, daily head hash and daily random re-fetch. Keep receipts as rows and the operator's "I found this" test.
- The capture-recapture number and "adapting to each agent's miss record" (actor identity is self-declared).
- Four dig windows as four orders: incremental sweeps already catch late uploads; keep windows for search routes only.
- `adopt` and `reconcile` as agent commands: make them operator-started jobs.
- The vault rewrite, in Milestones A and B.
- Automatic pace speed-up; id-range and numbered-file probing.
- Depth and Flow dials before there is data to tune them on.
- Lanes view, Survey and Compare modes, nine-slot palette, paint mode, tag parents and saved views in the first gallery. A grid, a viewer, tags and notes answer R9, R10 and R17.
- Sheet `face` mode until T18 is answered.
- CUI Studio hand-off from this plan: say it is deferred instead of leaving it half-open.

</topic>
