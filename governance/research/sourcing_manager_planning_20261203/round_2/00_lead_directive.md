---
file_id: sourcing-manager-planning-round-2-directive
file_kind: research_brief
updated_at: 2026-12-03
---

<topic id="inputs" status="active">

# Round 2 directive from the lead

Read before you start:

- `../round_1/SYNTHESIS.md` (draft v1, all roles combined)
- `../round_1/critique_red_team.md`
- `../round_1/critique_operator_advocate.md`
- `../round_1/critique_scope_feasibility.md`

Operator update since round 1: the calendar idea stays; all older scrape plans are abandoned; scrape jobs restart, or existing jobs are restructured, to conform to the method this team proposes.

Round 2 is about correcting, cutting and verifying. No new mechanisms unless they replace two old ones.

</topic>

<topic id="lead-decisions" status="active">

## Decisions taken by the lead (work inside these)

- L1. Version one is small and visible-first. Milestone 1 is things the operator can see and enjoy on pictures already in the library: subjects, calendar, a real gallery, tags, notes, favourites and hide. It needs no network, no migration and no new job lane. Milestone 2 is one working dig loop on the existing image crawler, the "while you were away" screen, and adoption of an old job from its ledgers. Everything else is later.
- L2. VoxVulgi is the clock for mechanical work. Listing a gallery, walking an account, running a fixed query list: VoxVulgi runs these itself as jobs. Agents get only work that needs judgement (finding new sources, deciding identity, reading a community thread, deciding where a lead belongs).
- L3. Only what VoxVulgi measured can close a coverage cell. Anything an agent supplies (roster, family, date window, alias, "nothing there") is a claim. A blocked or soft-blocked source is never "nothing found".
- L4. The closing rule must be honest arithmetic: at the shipped pacing budgets a normal cell must be closable in hours, not weeks. Show the numbers.
- L5. Working name is Sourcebook. The operator decides the name. Keep the operator-facing vocabulary to about ten plain words.
- L6. VoxVulgi owns the working calendar. In version one VoxVulgi reads the existing Obsidian timeline vault and does not write to it; the existing timeline skill stays its only writer. Whether VoxVulgi ever writes the vault is decided later.
- L7. Files are stored under opaque hash names. Before any file is stored that way, a recovery path must exist that survives loss of the database (who the picture is, where it came from, its tags, notes and event). A readable copy can be made on demand.
- L8. Agents drive the operator's normal running app through the bridge, and must never change what the operator is looking at. Sourcing commands get their own narrow permission; a sourcing agent's token must not reach destructive commands.
- L9. Out of version one unless a critic's point is disproved: hash chain, fencing numbers, blind second-agent pass, thin-yield model, a new job lane, a receipts table separate from the existing receipt mechanism, the vault rewriter, gallery-dl, the frame lane, search across notes. Simple expiring claims stay.
- L10. Crates: about four at Milestone 1 and about seven at version one. A crate boundary follows a transaction boundary: one capture write must not span several table-owner crates.
- L11. The final plan is a short illustrated part for the operator (two pages) plus appendices per role. Operator questions: fifteen or fewer, one line each, each with a default.
- L12. The account and home-connection risk of automated fetching through signed-in sessions is stated plainly to the operator, not softened.

</topic>

<topic id="must-verify" status="active">

## Facts that must be verified in source this round (read-only, no builds, no app launch)

Each is assigned below. Report the file and line you read. If you cannot verify, say NOT_INSPECTED and what would settle it.

- V1. Field-level shape of the existing library item, tag, source-identity, provenance and lineage tables (engine schema).
- V2. Whether a sourced picture can be an existing library item with side records (decision T1).
- V3. Shape of the Obsidian timeline vault files and the timeline skill's contract (`C:\Users\Ilja Smets\.claude\skills\maintain-kpop-member-timelines\SKILL.md` names the vault and rules).
- V4. How the existing YouTube, Instagram and TikTok lanes pace themselves today, and whether one host gate can cover them.
- V5. The store seam: `product/engine/src/surreal_trial.rs` (write path, the process-wide write mutex, error types), and what a new crate needs from it.
- V6. How new tables get created at startup today, and whether startup tolerates unknown or added tables.
- V7. How a job lane claims work today (`Lane::claim` or equivalent).
- V8. Bridge: what one token can reach, which commands are destructive, how actor identity is established, whether the navigate command changes the operator's visible page, and whether the normal app can run minimised while agents work.
- V9. The pinned HTTP client version's connection pool behaviour toward the local database (the round 1 note about idle sockets).
- V10. What the 2.4 million files in the newest job folder mostly are, from its ledgers and topology only (never walk the tree).
- V11. The reuse candidates in the local shared asset repository (`D:\Projects\LLM projects\.assets\assets`: `hsscrap`, `rss`, `Ferric_Forager`, `handshake_canonical_json`): what each is and whether it fits. Read-only; no fetch, no scripts.
- V12. CUI Studio's sorter headless commands (`D:\Projects\LLM projects\cui-studio`), enough to define a hand-off. Top-level docs only.
- V13. The 19 frontend tests that read the big page component as text: what they assert.
- V14. Free space and where VoxVulgi keeps its database, thumbnails and staging (the red team found C: nearly full).

</topic>

<topic id="assignments" status="active">

## Assignments per role

Every role: answer each critic point aimed at your area (accept, reject with reason, or change); cut your area down to what Milestone 1 and Milestone 2 need and list the rest as "later"; resolve the contradictions the scope critic listed that touch your area.

**UI / front-end**: V13. Milestone 1 screens in detail: gallery on existing library pictures, favourites, hide, notes literally under the picture, tags, subject page, calendar. One "while you were away" screen. One colour per event for coverage. A "Dig deeper" button and one "How thorough" setting. Collector actions (rest of this post, everything from this source, looks like this, albums, era as a date span, slideshow, undo). "Make a readable copy". Forgiving quick-add, paste a screenshot, reminders. Agree thumbnail numbers with runtime. Confirm agents never move the operator's view. Final operator vocabulary (about ten words).

**Workflow**: V3 (skill contract), V10. Redesign depth under L2, L3, L4 with the arithmetic shown. Replace the two dials. Define what version one of the lifecycle contains. Define the content of "while you were away". Migration from ledgers only, step by step, for one old job. Hand-off to Facial and to CUI Studio's sorter as one neutral manifest.

**Data model**: V1, V2, V3 (file shapes), V6. Decide T1 and the tag-table question from the real schema. Cut the table list to Milestone 1 and Milestone 2. Group tables by transaction. Design the recovery path of L7 with runtime. Decide whether adopting by hard link on the same NTFS volume is the safe migration. Check the eight-family grid against the newest job's source log (sample, do not load).

**Acquisition**: V4, V11. Which work VoxVulgi can run by itself per source family (L2). The Milestone 2 slice on the existing crawler: which three sources first, judged by the tool census. Soft-block detection. The plain risk statement of L12. A private-address guard for the crawler. Park gallery-dl and frames as later, each with the spike that would justify it.

**Runtime reliability**: V5, V9, V14. The write path consistent with the existing write mutex. Crash between file move and commit. The recovery journal of L7 with data model. Minimal gates for Milestone 1 (no network) and Milestone 2. Redo the budget arithmetic with workflow. Bridge safety under L8 (with agent tooling). Thumbnail rates with UI.

**Agent tooling**: V8, V12. The command set for Milestone 2 (aim for eight or fewer), judgement orders only. The narrow sourcing permission. Whether agents need a way to look at batches of pictures in version one or Facial covers it. The manual chapter for version one. Whether the small command-line client is needed in version one.

**Architecture and delivery**: V5, V6, V7. One ordered packet list reconciling the scope critic's leaner list with the red team's gates: for each packet the visible result, the proof evidence, dependencies, decision gates and rollback points. An explicit "not in version one" list. The crate set under L10. What starting beside the unfinished packets WP-0351 to WP-0355 means in practice.

Write your round 2 report to `round_2/<your_role_file>.md` (same file name as round 1). Lead with what changed since round 1. Maximum about 2200 words. Return a summary of at most 250 words and the path.

</topic>
