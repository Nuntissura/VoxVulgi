---
file_id: sourcing-manager-planning-20261203-round2-workflow
file_kind: research_report
updated_at: 2026-12-03
role: workflow_expert
round: 2
---

<topic id="what-changed">

# Workflow report, round 2

## What changed since round 1

| Round 1 | Round 2 | Why |
|---|---|---|
| Agents run sweeps and probes that VV deals out | VV runs every **walk** and **search** itself; agents get judgement tasks only | L2 |
| Cell closes on six conditions, three fed by agents | Colour is computed from VV-measured walks; agent input can raise an obligation, never lower one | L3 |
| Required queries per cell | None. Work scales with sources, not with events x kinds | L4 |
| Saturation rule | Removed. End of listing is measured, with a control check | Gameable |
| Thin flag, blind second pass, overlap estimate | Out of version one | L9 |
| Depth and Flow dials | One setting, "How thorough"; pauses are automatic and shown as Waiting | Operator advocate |
| Dig windows at day 1, 7, 30, 180 | Removed. A weekly walk of every source catches late uploads | Red team |
| Eight stages | Four in version one: Add subject, Calendar, Walk, Find more | L1 |
| VV takes over the Obsidian timeline | VV reads it, never writes it | L6, verified |
| Adopt by hashing the old tree | Adopt only files named by ledgers | V10 |
| Status ladder of six words | Wrong: the skill has eleven; mapping below | V3 |

Operator words stay at ten: Subject, Event, Source, Picture, Tag, Note, Favourite, New, Dug (Not started / Partly / Dug), Waiting. "Walk", "link to check" and "task" are internal.

</topic>

<topic id="verified">

## Verified this round (read-only)

**V3, timeline skill contract** (`maintain-kpop-member-timelines`).

- Single writer, append-only: `SKILL.md:36` ("never rewrite prior facts"), `:45` (the coordinator is the only writer of canonical facts), `rules.yaml:21` and `:36` (workers never author ingestable documents; sources enter only through Facial's ledger command, `SKILL.md:31`). VV may not write the vault and may not push events into it.
- The vault location is not in the skill; roots are resolved per run (`SKILL.md:14-16`). VV needs one operator-chosen folder setting.
- Stores are versioned logs (`schemas.yaml:24-32`). A reader replays and takes the latest record per entity. Paths: `timeline-data/planned-events.jsonl`, `event-registry.jsonl` and five more (config template `:5-13`).
- A VV event is the skill's occurrence (`SKILL.md:35`), one ID across all members.
- Status ladder, eleven values (`rules.yaml:84-95`), shown as five words: *Coming up* (announced, tentative, confirmed, reinstated), *Moved* (changed, postponed), *Cancelled*, *Happened* (occurred-awaiting-proof, occurred-verified, corrected), *Unclear* (unresolved). A passed date does not prove the event happened (`rules.yaml:14`).
- Time precision, eight values (`rules.yaml:185`), each mapped to earliest and latest day.
- Presence is per member with evidence (`rules.yaml:20`, `:35`): a group event shows as "group event, her presence not confirmed".
- The skill's coverage records are written by its coordinator (`SKILL.md:43`): claims under L3, no Dug credit.
- NOT_INSPECTED: the vault files themselves. Opening `timeline-maintenance.yaml` in the vault settles it.

**V10, what the 2.4 million files are** (ledgers and topology only; no tree walk).

- Facial's retirement manifest: 2,422,993 files, 5,193 folders, 571.75 GB, excluding `.facial` (`manifest.json:64-66`). Thumbnails are only 5,181 files (`:98-100`). Average file: 236 KB.
- Stills named by ledgers: 4,105 accepted + 544 operator rejects + 656 small = **5,305 files, 0.2%**.
- Frame ledger, streamed once: 176,372 rows, 174,084 accepted, from 503 videos. The highest frame number per video sums to **757,654**, so at least that many raw frames were extracted. Raw frames stay in the review folder after the video is deleted (`mining_playbook_and_lessons.md:227`: one fancam had 22 frames in the dataset and 776 on disk). Extraction ran at 4 frames a second toward a 1,200,000 target (sub-task file).
- **Verified: at least 933,000 files (38%) are video frames** (raw frames plus accepted copies).
- **Inferred, not counted:** most of the other 1.48 million are also raw frames (videos with no accepted frame, repeat extractions); the average size and low folder count fit. Other candidates: review copies of stills, `.git` objects, vendored tool files. One count per top-level folder, with the operator's yes, settles it.
- Consequence: version one adopts 5,305 files; about 175,000 frames come later; about 2.2 million files are never touched.

</topic>

<topic id="depth-redesign">

## Depth, redesigned

**Unit of work: the walk.** One walk lists one source from newest to its end, fetches every picture it lists, and records what VV saw: pages, items, how the listing ended. One walk serves every event of the subject at once.

**How a walk can end (measured by VV, never typed):**

| End | Meaning | Effect |
|---|---|---|
| True end | The site's own "no next page", and the control check passed | Counts |
| Reached known | Met the newest item of the previous clean walk | Counts (weekly upkeep) |
| Capped | The site shows only its newest N, or the day budget ran out | Older dates stay Partly, with a sentence |
| Blocked | Block signal, challenge page, or control check failed | Waiting. Never "nothing found" |
| Empty, unconfirmed | Zero items on a first walk | Partly, one operator glance |

Control check: each walk re-requests one page VV already holds from that source. No answer means blocked, not empty.

**Colour of an event for one kind of source:**

- **Not started**: no source of that kind is listed, or none walked.
- **Partly**: some sources walked past the event's date, or a walk was capped, or links to check remain unfetched.
- **Dug**: every listed source of that kind has a counting walk that passed the event's date, and no unfetched links remain. Shown with its basis: "Dug, 3 sources".
- **Waiting**: a source is blocked or needs the operator.

The event's date window is computed by VV (date in the post text first, then post date, fixed margin per kind). The event's single colour is the weakest of its kinds.

**Claims and measurements (L3).**

| An agent or old ledger may | Effect |
|---|---|
| Add a source, an alias, a link, an event | Applies at once; cells drop to Partly |
| Remove or deactivate a source, change its kind, drop an alias | Proposal; needs the operator's tick |
| Dismiss a link | Stored as the agent's opinion; only a VV fetch result or the operator clears it |
| Say "nothing there" or "done" | Shown beside the evidence; changes nothing |

The red team's six bypasses, one by one: (a) a one-source roster is visible in the label and cannot be shrunk by an agent; (b) dismissals do not clear links; (c) saturation no longer exists; (d) the control check turns empty pages into Waiting; (e) agents cannot propose site profiles in version one, only three shipped ones exist; (f) capped is its own end.

**What Dug honestly means:** every source we know of this kind was walked through this date and VV saw the end. It does not mean the internet is empty. The gap is covered by the source count in the label, agents' find-sources tasks, and the operator's "I found one you missed", counted weekly.

**The arithmetic (L4).** Pacing values are the round 1 proposals (unknown site 1 request per 2 s and 2,000 pages a day; Korean community 4 s and 500 a day; image host 2 per second; search 300 queries a day). Source sizes are assumptions, except the 118 gallery links one old job carried for one subject.

| Source | List pages | Listing time | Pictures | Fetch time | Total | Of day budget |
|---|---|---|---|---|---|---|
| Gallery site, 150 galleries | 158 | 5 min | 1,800 | 15 min | 20 min | 8% |
| Gallery site, 1,500 galleries (large subject) | 1,550 | 52 min | 18,000 | 2.5 h | 3.4 h | 78% |
| Press photo desk, 300 articles | 330 | 11 min | 1,500 | 13 min | 24 min | 17% |
| Korean board, 400 posts | 420 | 28 min | 2,000 | 17 min | 45 min | 84% |

- Three sources for a subject the size of job 0007: about **1.5 hours** of background time and **908 page requests**, with no agent time. That colours 456 events x 3 kinds = 1,368 cells: **0.66 requests per cell**, against the red team's 12 queries per cell.
- Weekly upkeep: about 3 pages per source, 9 requests.
- A source larger than its day budget (a board over 500 posts) takes two or more days and stays Partly meanwhile. Honest, and it needs nobody.
- Search no longer closes anything. Default: one fixed list per subject, at most 40 queries per engine per week (2 minutes; 13% of one day's budget). The 73-day figure came from 21,900 required queries; that requirement is gone.
- Projection, not version one: 21 signed-in fan accounts x up to 160 pages = 3,360 requests; at an assumed 500 a day, 7 days of trickle. The real cap is not set.

</topic>

<topic id="how-thorough">

## "How thorough" replaces the two dials

| Step | What VV does by itself |
|---|---|
| Quick | Weekly walk of known sources, new items only |
| Normal (default) | Each source once to its true end, then weekly; the subject search list weekly |
| Thorough | Normal, plus 6 searches for each event that is Partly or has no pictures, plus a monthly full re-walk |

Thorough for all 456 events is 2,736 queries: 9 days on one engine, in the background, and it gates nothing. **Dig deeper** on one event is Thorough for that event now (6 queries, 18 seconds) plus one find-sources task for agents.

There is no review-pile setting in version one because VV does not sort. Pauses come only from measured conditions (site blocked, sign-in needed, disk low) and appear as Waiting with a sentence. With no thresholds to argue over, there is nothing for rule patches to tune.

</topic>

<topic id="lifecycle-v1">

## Version one of the lifecycle

| Step | Milestone | Who | Content |
|---|---|---|---|
| Add subject | 1 | Operator | Name, aliases, birth date. Pictures already in the library can be given the subject |
| Calendar | 1 | Operator, VV | Read the vault (read-only); quick add; bulk-confirm candidates. Events from notes are edited in the notes; VV-added events stay in VV. A likely double is linked, never merged silently |
| Walk | 2 | VV | Three shipped sources on the existing crawler; colours computed |
| Find more | 2 | Agents, operator | Agent tasks: find sources; decide which event a link or an unplaced picture belongs to. Operator: Dig deeper; I found one you missed |
| Adopt old job | 2 | Operator starts, VV runs | Below |

Agent tasks are simple expiring claims; expiry is computed when read. A task never holds a walk.

Later: second-pass checks (only if version one shows false Dug), automated Facial hand-off, kept-yield feedback, frames, signed-in accounts, sources suggested from repeated credit handles.

</topic>

<topic id="while-you-were-away">

## "While you were away"

One screen, built on open from VV-measured rows, since the operator last looked.

1. **Three sentences.** "VoxVulgi walked 14 sources and found 212 new pictures for 9 events. 3 events are now Dug, 5 Partly. 1 thing is waiting for you."
2. **Waiting for you**, at most five lines, one button each: sign in; confirm a source removal; "this source returned nothing, still alive?"; disk low; "agents suggest 4 new sources".
3. **New pictures**: a strip per event, up to eight, opening the gallery on New.
4. **Calendar**: the next seven days; events that passed and are not Dug.
5. **Trust line**: "You found 2 pictures VoxVulgi had missed (1 from a source it did not know). Agent tasks done: 6, expired: 1. Pictures that arrived without a VoxVulgi fetch record: 0."
6. **Details**: activity list and the per-kind view.

Rejected from the operator advocate: "scripts written by agents: 0". VV cannot measure that; the fetch-record line is the measurable form.

</topic>

<topic id="migration-one-job">

## Migration of one old job (0007 stills), from ledgers only

1. The operator starts it and picks the job folder. Not an agent command.
2. VV reads the topology file only to locate the ledgers and the two folders below.
3. **Dry run, no writes.** Stream the stills ledger (8,626 rows), its event log (13,256) and the small-image ledger (755). Replay events to one final state per picture; the row field is stale.
4. List **two named folders, one level**: accepted and operator rejects. The operator rejects by moving files, so paths in the ledger are stale; file names carry the hash prefix, which gives the match. Nothing else is listed.
5. Report for approval: rows, files present, missing, hash repeats (29 known), and the plain warning that most pictures will have no event yet.
6. **Register** each present file: hash it, compare with the ledger, write the recovery record (L7), then link it into the store. About 5,300 files; minutes of machine time. A hash mismatch is flagged, not adopted.
7. **Facts** carried as "from the old job" (claims): source link (8,623 rows), account (1,167), event date (1,529), event ID (92). Files in operator rejects become Hidden with origin operator; agent corrections become Hidden with origin agent.
8. **Events**: the 456-row registry enters as unconfirmed candidates beside the vault's events. Pictures attach by event ID, then by exact date; the rest wait under "No event yet" as agent tasks.
9. **Sources**: the 21-account list is imported; those accounts show Waiting (sign-in, later).
10. **Colours**: nothing starts Dug. Old "exhausted" claims are not imported. Old pictures count on their events and stop re-downloads by hash.
11. The job is recorded as frozen. VV writes nothing inside it. Proof: adopted count equals present files with matching hash; zero writes under the job root.

Later: accepted frames (frame number divided by 4 gives the second in the video), then jobs 0004 to 0006.

</topic>

<topic id="hand-off-manifest">

## One neutral hand-off manifest

One format serves "Make a readable copy", Facial and CUI Studio's sorter.

- **Folder**: one long-lived folder per subject, files linked under their hash names, so Facial's path-keyed notes survive.
- **Manifest** (in VV's data, not beside the pictures): manifest ID, created time, opaque subject reference; per file: sha256, file name, bytes, width, height, still or frame, event date earliest and latest with precision, age at capture as a range, first seen, kind of source. No links or account names by default.
- **Decisions back**: read by sha256 from each app's own records, never written by VV; stored with decision, reason, who decided (operator, tool, agent) and which app.
- Version one: VV makes the folder and shows "Open in Facial". Driving Facial's command line from VV is later.

</topic>

<topic id="critic-points">

## Critic points in my area

| Point | Answer |
|---|---|
| Red team 1, 2, 3 (gameable; months to close; agents as the clock) | Accepted; redesign and arithmetic above |
| Red team 6 (vault contract), 9 (migration) | Accepted; verified; ledger-only |
| Red team small: overlap maths, daily re-fetch, lease expiry, post date | Dropped; dropped; computed at read; text date first |
| Operator advocate 3, 4, 5; scope 1, 5, 6, 8, 9 | Accepted |
| Contradiction 8 (what an order is) | A walk is one source across all events and belongs to VV. A task is one judgement and belongs to an agent |
| Contradiction 9 (waivers) | Only the operator can mark a kind "Skipped" for a subject. No waivers remain |
| Contradiction 10 (review sheets in VV) | None in version one |
| Contradiction 11 (event ladder) | Vault status stored as written; five display words |

## For the operator (three, each with a default)

1. How thorough by default? *Normal.*
2. For an old job, may VoxVulgi list two of its folders (accepted and your rejects) and nothing else? *Yes.*
3. Events from your notes are edited in your notes, not in VoxVulgi. Acceptable for now? *Yes.*

</topic>
