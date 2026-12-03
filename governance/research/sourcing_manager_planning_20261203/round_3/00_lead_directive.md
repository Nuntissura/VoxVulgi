---
file_id: sourcing-manager-planning-round-3-directive
file_kind: research_brief
updated_at: 2026-12-03
---

<topic id="inputs" status="active">

# Round 3 directive from the lead (final round)

Read before you start:

- `../round_2/SYNTHESIS.md` (draft v2)
- `../round_2/critique_red_team.md`
- `../round_2/critique_operator_advocate.md`
- `../round_2/critique_scope_feasibility.md`

Round 3 settles the plan. Every open item ends this round as a decision, a named spike with a pass value, or an operator question. Lead decisions L1 to L12 from round 2 still hold except where changed below.

</topic>

<topic id="lead-decisions-round-3" status="active">

## Lead decisions for round 3

- M1. **Existing archivers become sources in version one.** A YouTube channel, Instagram account or TikTok account that VoxVulgi already archives can be linked to a subject as a source. The existing lane keeps doing the fetching with its own pacing and sign-in; Sourcebook adds no fetch code for those hosts. Sourcebook reads what the lane downloaded, shows the pictures and videos in the subject's book, and places them on the calendar by upload date (marked as placed by date, not confirmed). A finished refresh of that subscription counts as a measured walk of that source. This answers R6 and gives the dig loop real material even if a public site refuses us. Design it fully: records, screens, which packet, proof.
- M2. **The colour of an event must carry information.** Replace "weakest kind, no exemptions". The colour is computed over the sources VoxVulgi can reach today. Known sources it cannot reach yet (for example a fan account on X) are shown as a separate plain marker with a count, never as green and never by turning everything amber. Define the rule exactly, including an event with no listed source and the first subject's realistic picture. The mock-up must show only states the first subject can really reach.
- M3. **A clock exists.** Something must queue the next slice and the periodic re-walk. Reuse an existing VoxVulgi scheduling mechanism if one exists (subscription refresh scheduling); otherwise define the smallest one. "No timer" and "weekly walks" may not both stand.
- M4. **Old pictures early if the library is thin.** Nobody has verified how many pictures VoxVulgi's library holds today. Packet 0 measures it. The plan states both orders and the rule that picks one: if the library holds fewer than a useful number of pictures, recovery and adoption of the old job's accepted stills move up to directly after tags and notes, before subjects and calendar.
- M5. **Packet 7 splits** into: bridge hardening and seats; one source end to end; two more sources; agent tasks and commands. The existing bridge holes (token-less navigate, snapshot and dump; wildcard cross-origin header; one token reaching destructive commands) are closed in an early packet of their own, before any Sourcebook command ships, with the documented agent flows and the repo authority text updated in the same packet.
- M6. **The capture write is one agreed sequence** across data model, architecture and runtime: staging → hash → journal → rename to hash name → database. State honestly which engine files need a hook. "Milestone 2 edits only the crawler file" is withdrawn unless proven.
- M7. **Suggested tags never appear in search or filters** until the operator accepts them. Tag filtering gets the index it needs.
- M8. **Adding work is not free.** A source proposed by an agent is test-walked by VoxVulgi and stays "proposed" (not affecting any colour) until the test walk shows it is about the subject. Seat limits get numbers. Add the measured "mentioned but not listed" counter if it is cheap: VoxVulgi counts account names and source credits it saw in fetched pages that are not in the source list.
- M9. **The journal covers everything needed to rebuild**: subjects, events, sources, which picture belongs to whom and to which event, tags, notes, favourites, hidden. Restoring into the app is a packet, not only a standalone rebuild. Concurrent saves cannot lose an update.
- M10. Saves never run on the window thread.
- M11. Crawler fixes are on by default for every Sourcebook run, each with named proof.
- M12. **First sources must be real.** One public gallery site already refused an automated fetch. Choose the first sources by what can be reached politely today, with a fallback order. Make the long-tail path explicit: an agent that finds pictures on any site by its own browsing hands VoxVulgi the direct links with the page they came from, and VoxVulgi fetches them paced and records the provenance. That one hand-in replaces most of the old throwaway scripts.
- M13. **The milestone after version one is designed to packet-outline level**, in the order the operator most likely wants: the main Media Library on the new gallery; video frames from library videos (CPU only); hand-off runs to Facial with decisions read back; the remaining old jobs and accepted frames; reading X if the operator says yes; the first extraction from the big engine crate, with the trigger that starts it.
- M14. Operator questions: twelve or fewer. Base: the operator advocate's ten.
- M15. Part 1 corrections: say what the operator does with agents now; no jargon ("home address", "challenge pages", "walked", "ledgers" get plain words; one word for the safety copy); small pictures on calendar rows; a Windows notification for "waiting for you" on by default; paste a link or a screenshot onto an event as an attachment (no text recognition).
- M16. Accepted: the old job's 456-event list enters the calendar in Milestone 1 as unconfirmed candidates. It is a read of one file and moves nothing.

</topic>

<topic id="assignments" status="active">

## Assignments

Every role: answer each round 2 critic point aimed at your area; settle your items from the "For round 3" list at the end of draft v2; give final text for your appendix (compact, at most 400 words) and a list of the spikes you own, each with what is measured and the value that passes.

**UI / front-end**: M1 screens (linking a subscription to a subject; videos in the book; pictures and videos on calendar rows), M2 display rule with workflow, M15, the tile numbers with runtime, manual topics for the Milestone 1 screens with agent tooling, the Milestone 3 Media Library switch outline (what moves, what the 19 text-reading tests need), final Part 1 wireframes showing only reachable states.

**Workflow**: M2 rule, M3 with runtime, M4 rule, M8 (proposed sources, the "mentioned but not listed" counter), the operator's week with M1 in place, what the operator does with agents now, the remaining old jobs and frames order (M13), final operator question list (M14) with the operator advocate's list as base.

**Data model**: M1 records (source that is an existing subscription; placement by upload date; videos as items in a book), M6 with architecture and runtime, M7, M9 journal contents and restore, album storage, a home for every agent answer, second capture of the same bytes, adoption write path, ledger shapes of jobs 0004 to 0006 (headers and samples only; never walk the trees; no credential files).

**Acquisition**: M12 (check reachability of candidate first sources with one polite public page request each at most, no sign-in; report status codes; choose three plus fallbacks), M11 proofs, M1 (what a finished refresh of each provider lane proves and what it does not), frame lane outline for Milestone 3 (CPU only, from videos already in the library, cost per hour of video as a spike), the X decision outline (what would be needed if the operator says yes; pacing and risk only, no evasion).

**Runtime reliability**: M3 clock, M6, M9 concurrency, M10, seat limits numbers (M8), crash table consistent with M6, which packet 0 spikes exist with pass values, tile numbers with UI.

**Agent tooling**: M5 bridge hardening packet (exact route changes, what documented flows change, what the repo authority text must say), M8 seat limits, the hand-in of direct links (M12) as part of `sourcebook.suggest`, final command table and manual chapter outline, how an agent session looks in version one from start to finish.

**Architecture and delivery**: the final ordered packet list with M1, M4, M5 applied (each with visible result, proof, dependencies, gate, rollback), packet 0 as a real packet (ten spikes with pass values, throwaway worktree), M6 engine hooks listed by file, M13 outline including the first engine extraction and its trigger, crate table final, the thirteen contradictions the scope critic listed each resolved.

Write to `round_3/<your_role_file>.md` (same file names). Maximum about 2000 words. Lead with decisions. Return a summary of at most 250 words and the path.

</topic>
