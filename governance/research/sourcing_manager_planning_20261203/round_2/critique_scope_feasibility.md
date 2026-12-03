---
file_id: sourcing-manager-planning-20261203-round-2-critique-scope-feasibility
file_kind: critique
updated_at: 2026-12-03
role: scope, feasibility and sequencing critic
round: 2
reviews: round_2/SYNTHESIS.md (draft_v2)
authority: none (planning input)
---

<topic id="scorecard" summary="Round 1 corrections scored">

# Round 1 corrections

| # | Correction | Score | Note |
|---|---|---|---|
| 1 | Depth loop as a thin slice, earlier | Partly | It is thin and on the existing crawler, but still packet 7 of 8, and it excludes the sources where the old failure happened |
| 2 | Decide "picture = library item" first | Done | Decision 13, from the real schema |
| 3 | Split the seams packet | Done | Residue: packet 2 now carries port, registry, schema step, journal and three crates |
| 4 | Four crates first | Done | 4 then 7 |
| 5 | No vault writing | Done | |
| 6 | Adoption from ledgers only | Done | Two errors remain (contradictions 7, 8) |
| 7 | Reuse Images lane and receipt files | Done | Leaves a scheduler gap (contradiction 3) |
| 8 | No VV review sheets | Done | |
| 9 | Defer unproven mechanisms | Done | |
| 10 | Gates, rollback, exclusions, back-up with first data | Partly | Present, but the journal is written from packet 2 and first read in packet 5, after gate G1; spikes have no pass values |

</topic>

<topic id="verdict" summary="Overall judgement of v2">

# Verdict

Version two is the right size and the right order for Milestone 1. Milestone 2 is right in order, but packet 7 is three to five packets, and several of its "no engine edit" claims do not survive a reading of the crawler. Nothing asked for was cut without a reason, with one exception: the cheap way to bring the existing Instagram, TikTok and YouTube archivers into a subject's book is neither in version one nor on the later list.

</topic>

<topic id="resolutions-checked" summary="The four resolutions against source, read-only">

# Resolutions checked in source

| Resolution | Finding | Verdict |
|---|---|---|
| Sourcebook writes take the existing write lock | Grep: 164 lock calls in 38 engine files, so the lock is the house rule. Holders keep it across several round trips (`surreal_trial_images.rs:617-662`) and it has no timeout | Holds. Saves must run on a blocking worker and show "saving…"; the spike sets the wait that reopens it |
| Engine keeps one capture transaction; side rows afterwards from lineage | Lineage is indexed by job (`surreal_desktop_bootstrap.rs:81`), so "afterwards" is cheap. But: (a) lineage and provenance are one row per item, and a known picture is refused before download, so a second find of the same bytes leaves nothing to derive; (b) the page link is passed to the finishing function and not stored (`surreal_trial_images.rs:683`, `:714`); (c) a file must sit inside the job's own folder (`:687`; `surreal_trial_workers.rs:645-650`), so one shared hash-named store needs an engine edit; (d) a path that already exists makes the transaction throw (`:699-701`) | Holds only for "first find of a picture, in the job's folder". Hash names, second captures, page links and the journal-before-file order each need a hook in `surreal_trial_images.rs` or `image_batch.rs` |
| Sourced picture is a library item with side records | The crawler already creates the item, provenance and lineage in one transaction (`:698-719`); the hash is known before the file is written (`image_batch.rs:1730-1791`). Today's name is `<url stem>_<12 hex>` under `<host>/images/`, so R7 is broken today and fixed by one naming change | Holds |
| Tags reuse the four existing tables | Shapes as stated (`empty_sqlite_v68.json`). Readers select by `vv_id`, `tag_id`, `item_id` with no state filter (`surreal_desktop_job_search.rs:35-46`); delete-with-item works (`surreal_parity_archive_admin.rs:96-97`). Indexes exist on `item_id` only | Holds for applied tags. A `rejected` link row or an agent suggestion in `smart_tag` would match today's library search. "Pictures with tag X" needs a new index on `tag_id`. Live row counts NOT_INSPECTED |

Also confirmed: `/agent/navigate` needs no token (`surreal_desktop_bridge.rs:88`); `enqueue_image_request` is public (`surreal_trial_workers.rs:456`).

</topic>

<topic id="packet-review" summary="Each packet: size, order, proof, visible result">

# The nine packets

| # | Size and order | Headless proof | Operator sees |
|---|---|---|---|
| 0 | See `packet-zero` | Governance plus spike files | Plan page |
| 1 | Right. But decision 3 gives it a new tile cache with workers on another disk; "no crate" then puts that code in the big crates (R18) | Yes with fixture pictures, if the snapshot spike passes | Yes, if the library holds pictures worth seeing (not counted by anyone) |
| 2 | Heaviest of Milestone 1: first workspace, first engine dependency, startup step (packaged re-proof under `VV-STARTUP-004`), journal. Keep as one, but add journal replay into an emptied profile copy here, not in packet 5 | Yes | Yes |
| 3 | Right. "Add videos to a book" has no screen: the gallery shows pictures and the big page is untouched | Yes | Yes for pictures |
| 4 | Right. The 456-row import must drop its `fansites[]` and coverage fields (those tables arrive in packet 7) and keep the raw row | Yes, on copies of the files | Yes |
| 5 | Right place (before any hash name) | Yes | A folder on request |
| 6 | Right. Proof first on a subset copy; a hard link from a proof profile into the real job tree shares the bytes with the original | Yes | Yes, mostly a "No event yet" shelf |
| 7 | Too large; see `packet-seven` | Fixture yes; canary needs the operator's yes | Yes |
| 8 | Right | Yes, fed by fixture walks | Yes |

</topic>

<topic id="packet-zero" summary="Is packet 0 real">

# Packet 0

It is a real packet only if three things are written into it:

1. **A pass value per spike, set before it runs.** "Spikes passed" (G0) cannot fail today.
2. **Where spike code lives.** An empty crate consumed by the engine edits the engine manifest; a write test needs a harness. Both belong in a throwaway worktree, with only evidence files kept. Otherwise packet 0 is where the first seam lands unreviewed.
3. **The full spike list.** Three are named; ten are needed (`spikes`). Reading spikes cost nothing and settle most of round 3's open list.

</topic>

<topic id="packet-seven" summary="How packet 7 should split">

# Packet 7 split

It holds: three source profiles (one is a JSON API, which the HTML crawler cannot read), six crawler fixes, a walk mode, hash-named storage, side rows, pacing and daily caps, address guard, cells and colours, seats, bridge hardening, four task kinds, five commands, the client and a manual chapter.

| New | Content | Operator sees | Needs |
|---|---|---|---|
| 7a | Bridge hardening and seats. Independent of Sourcebook; can run any time after packet 2 | "Agents cannot move your screen" (shown in the manual and a refused call) | — |
| 7b | Crawler fixes, address guard, pacing, one source on a fixture then live: walk, hash names, side rows, colours | Press Dig on one source; pictures arrive | G2, 5, 6 |
| 7c | Second and third source; roll-up by kind | Three sources on one event | 7b |
| 7d | Tasks, five commands, client, agent manual | Agent opinions marked on pictures | 7b, 7a |

</topic>

<topic id="milestone-leaks" summary="Milestone 1 items that need Milestone 2 work">

# Milestone 1 leaning on Milestone 2

- **Bridge.** Packet 2 registers agent-callable writes, seats arrive in packet 7. For five packets any agent on the normal app holds the all-powerful token. Change: Sourcebook and annotation writes from the bridge are refused on the normal profile until 7a, or 7a moves before packet 2 goes live.
- **Journal.** Written from packet 2, restore proven in packet 5. The operator's Milestone 1 notes rest on an unread format through G1. Change: replay test in packet 2.
- **456 events.** Importable in packet 4, but "confirm in bulk" is premature: 90 rows are unlabeled photo clusters and their pictures arrive in packet 6. Leave them unconfirmed until then.
- **Placement.** Adopted pictures get events only by exact date until `place` tasks exist (7d).
- **Scheduling.** "Tomorrow" lines and reminders are passive; fine.

</topic>

<topic id="later-list" summary="Order and credibility of the not-in-version-one list">

# The later list

- **Missing, and should be first or inside packet 3:** a standing link "this subscription belongs to this subject", with placement by upload date. It uses the existing archivers as they are, adds no fetching and no account risk, and is the only near road to Instagram, TikTok and YouTube content in a book (R6). Round 3 item 4 names it; the list does not.
- **Item 2 (signed-in X)** is where R5 is really answered. Let the operator choose at G4 between it and item 1; do not pre-order them.
- **Item 5 (frames)** is an explicit request (R6) sitting behind old-job frames; the order is defensible, but say what would trigger it.
- **Item 10** mixes the engine split (R18, asked for) with hash chains and fencing (likely never). That is not a believable road. Give the engine split its own line with a trigger: after WP-0354 closes, first extraction is the crawler, since Milestone 2 already edits it.
- Items 1, 3, 4, 6 to 9: sensible.

</topic>

<topic id="cuts" summary="What round 2 removed that the operator asked for">

# Has it cut too much?

| Asked | Version one | Defensible? |
|---|---|---|
| R4, R5: dig every site and platform, deeply | Three public sites; fan accounts stay amber | Yes on risk (L12), and stated plainly. But version one proves the mechanism, not the fix |
| R6: frames; work with existing archivers | Frames later; archiver items added by hand | Frames yes. The by-hand-only link no: it is cheap and undesigned |
| R12: single primitives for rebuilt tools | About 45 of 212 scripts replaced; agents get no fetch tool | Yes under L2, if the manual says what an agent does for a site with no profile (suggest it; never script it) |
| R10: notes | Kept; search across notes cut | Yes |
| R17: gallery revamp | New page only; old page unchanged | Yes, given WP-0354 and the 19 text tests |
| R18: break up the app | New code in small crates; engine untouched; crawler fixes grow the engine | Yes for now; needs the trigger above |
| R21: old jobs | Job 0007 stills only | Yes |

</topic>

<topic id="contradictions" summary="Remaining contradictions with section references">

# Remaining contradictions

1. Delivery, "Milestone 2 edits only the crawler file", against packet 7 (seats and bridge files) and against the source: shared store, second captures and page links need `surreal_trial_images.rs`.
2. Appendix E crash steps (staging, journal line, rename, then database) against decision 2 (no engine hook; side rows afterwards). The crawler holds bytes in memory and has no staging.
3. Appendix E "no thread, no lane, no timer" against Method ("weekly walk", "monthly re-walk"), Part 1 ("next try 14:20") and Risks ("the next slice is queued after the last ends"). Something must wake.
4. Part 1 mock-up "(green) Dug, 3 sources … 3 events are now Dug" against decision 6 and Migration (21 fan accounts imported): no event of the first subject can turn green in version one.
5. Method: "the event's colour is its weakest kind" does not say what a kind with no listed source counts as. Either every event is Not started, or listing nothing is the easy way to green.
6. Part 1 mock-up "Search tags and notes" against L9 and Coverage R10.
7. Part 1 and question 8 "two folders" against "about 5,300 stills" (4,105 + 544 + 656 is three folders).
8. Migration "attach by event id (92 rows)": those ids point at the 43-row public event index, not the 456-row registry (digest 02).
9. Appendix C "upserts only" with a unique index on the hash: a refusal reason is lost (Appendix E), so a duplicate is indistinguishable from an error.
10. Appendix C "search already reads them" against the added `state` and suggestion rows (see resolutions).
11. Packet 1 "no crate" against decision 3 (new tile cache and workers).
12. Packet 3 "add videos to a book" against Appendix A (pictures tab only; big page untouched).
13. Gate G2 "WP-0351 closed or shown not to touch the crawl path": WP-0351 is the Image Archiver worker, which is the crawl path.

</topic>

<topic id="spikes" summary="Spikes before the first contract and the result that changes the plan">

# Spikes

| # | Spike | Before | Result that changes the plan |
|---|---|---|---|
| S1 | Count and kind of pictures in the live library (one read command) | 1 | Few or junk: Milestone 1 has nothing to enjoy; recovery and adoption move into it |
| S2 | Snapshot of a picture grid in a hidden window | 1 | Blank tiles: tiles stay data addresses, decision 3 changes |
| S3 | Profile copy: save wait under a running queue; 37,000-row write; filtered counts at 3 million rows | 2 | Routine waits over a few seconds reopen decision 1; slow counts remove totals from the gallery |
| S4 | Empty crate consumed by the engine; both lockfiles compared | 2 | Version drift: explicit pins |
| S5 | Tag tables: live counts, id type, reader behaviour with a `state` field | 2 | Rejections and suggestions move to an `sb_` table |
| S6 | Read the crawler: ordered listing walk, stop at a known item, resume from a cursor, report why it ended, write outside the job folder | 7 | Two or more "no": a walker outside the crawler is needed and 7b grows |
| S7 | Capture hook: hash name, existing-path throw, second capture, page link | 7 | Reopens decision 2 |
| S8 | What starts the next slice and the weekly walk | 7 | An engine tick edit or a new timer; Appendix E changes |
| S9 | One polite request to each of the three sources, after the risk statement | 7 | kpopping refused once already; two refusals mean other sources or a fixture-only dig |
| S10 | How an existing file becomes a library item without a copy; same volume for store and job | 6 | Copy instead of link; store location changes |

S1 and S2 must finish before packet 1's contract; the rest before the packet named.

</topic>
