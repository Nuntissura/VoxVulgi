---
file_id: sourcing-manager-planning-20261203-round1-workflow
file_kind: research_report
updated_at: 2026-12-03
role: workflow_expert
round: 1
---

<topic id="recommendations">

# Workflow report, round 1

One-line answer: **VV deals the work, VV's tools write the books, a grid cell closes only on measured evidence, and "done" is computed, never typed by an agent.**

| # | What | Why | Reuses | Risk and mitigation | Proof |
|---|---|---|---|---|---|
| W1 | Eight stages: Set up, Map, Sweep, Dig, Check, Hand off, Learn, Watch | Roster and timeline gave the best yield in job 0007 and arrived in week three | VV job queue, agent bridge; Facial review | Timeline polishing stalls imports; Map only reaches a floor, Sweep keeps growing it | New subject reaches first captures with zero hand-written scripts |
| W2 | Coverage grid: event x source family, five computed states | Hand-kept grid stayed `not_started` on 7 of 8 platforms for 456 events | VV provenance tables (shape UNVERIFIED) | Too many cells; roll up by era, grouped writes | Grid rebuilds from the tool log alone |
| W3 | Cells close by rule, never by claim | "Exhausted" overturned ten days later: 11 found where 50+ existed | New | Token probes; VV runs and measures probes itself | A fixture event with a known answer cannot be closed early |
| W4 | VV deals the next work order (lease with expiry) | Agents picked easy work and wandered | Bridge commands, actor and operation IDs | Bad order; operator pins and boosts | Two agents never hold one cell |
| W5 | Expected-yield flag ("thin") | About 4 stills per event went unnoticed against an operator ceiling of 100-300 | Per-kind medians from VV's own data | Weak early estimates; one-click waiver that tunes them | Thin cells always get a blind check |
| W6 | Blind second pass, compared by overlap of finds | An LLM reading another agent's report detects false success poorly (source 3) | Second agent session | Lazy checker; different query shapes, scored against operator finds | Planted items are found |
| W7 | Dig windows: day 1, 7, 30, 180 | Late uploads | VV recurring scheduling (fit UNVERIFIED) | Pile-up; overdue windows merge | Test event yields four dated orders |
| W8 | Two dials, Depth and Flow, replace rule patches | Nine patches in six hours swung both ways | Options page | Misuse; changes logged and reversible | A dial change alters dealing with no text edit |
| W9 | Frames are a separate lane: sample first, dense grab only where the subject appears | 174,995 frames in one folder; 1,436 frames counted as stills | VV video archivers, ffmpeg on CPU | Disk growth; own cap | Frame counts never enter still counts |
| W10 | Migrate by adoption: register old files in place; old "exhausted" claims earn no credit | Keeps every accepted image | Old ledgers as hints, sha256 | Renames orphan path-keyed Facial notes; no rename without approval and a journal | Files on disk equal adopted records, zero deleted |

</topic>

<topic id="lifecycle">

## Lifecycle

```text
OPERATOR          VV (manager and bookkeeper)                 AGENTS           FACIAL
new subject --> 1 SET UP   names, aliases, birth date,
                           source families, starter roster
                2 MAP      skeleton timeline from schedules <-- confirm, label
                           and imports (to a floor, not 100%)
                3 SWEEP    walk each dedicated source end   <-- run VV tools
                           to end; items land on the
                           timeline by post date; new
                           events appear by themselves
                4 DIG      deal work orders, thin cells     <-- run the probes
                           first; cells close on evidence       VV names
                5 CHECK    blind second pass: all thin      <-- second agent
                           cells + a sample of the rest
"I found this" ->          any miss reopens the cell
                6 HAND OFF neutral names, batch + list  ---------------------> identity, dedupe,
                           keyed by file fingerprint                           keep/review/cull
look, steer <-- 7 LEARN    decisions return by fingerprint <------------------ decisions
                           -> real yield, source scores
                8 WATCH    calendar: plan checks weekly, dig windows
                           day 1 / 7 / 30 / 180  (loops to 3 and 4)
```

| Stage | Enters | Leaves |
|---|---|---|
| Set up | A name | Subject record, family list, starter roster |
| Map | Official schedules, existing timeline notes, old registries | Events with date, precision, status |
| Sweep | Roster | Captures placed by date, found-first events, new accounts |
| Dig | Thin or untouched cells | Captures, leads, block records |
| Check | Sample of cells | Miss count, reopened cells |
| Hand off | Captures | Batch folder and manifest |
| Learn | Facial decisions (read only) | Kept-yield per cell, precision per source |
| Watch | Announcements | Planned events, dated orders |

Sweep is the main change to the operator's idea. Walking one dedicated account once fills a whole grid column and discovers events ("277 missed events recovered" came from enumeration). Event-by-event digging is then spent only on thin cells.

</topic>

<topic id="depth-mechanics">

## Depth as a property of the system

**Cell** = one event x one source family (controlled list of about twelve: official, press, fan accounts, Instagram, video, TikTok, forums, blogs, galleries, search engines, archives, regional platforms). One status vocabulary, all computed: `untouched`, `working`, `dug`, `blocked` (with what unblocks it and when VV retries), `not applicable` (operator or subject-type rule only).

**A cell becomes `dug` only when VV itself can see all six:**

1. Roster walked: every active source of that family has a VV-run enumeration whose cursor passed the end of the event window.
2. Query plan run: VV generated the required query shapes (aliases x event name x date strings x languages) and ran each through its own search tool.
3. Discovery run: one "who else posted this" probe; new accounts join the roster, which reopens other cells automatically.
4. Leads drained: every recorded lead is followed or dismissed with a reason.
5. Saturation: the last three probes each returned under 5% new items (new = unseen fingerprint, URL or media ID).
6. Yield sane: found is not far under expected; otherwise the cell is `thin` and needs the blind check or an operator waiver.

**Blind check.** A second agent gets the same cell, different query shapes, and no view of the first pass. VV compares finds. With 23 found first, 28 found second and 9 shared, about 72 probably exist (23 x 28 / 9), so the cell reopens. This is a flag, not a precise count. Rate: every thin cell, one in five others, adapting to each agent's miss record.

**Operator-beatable test.** Any URL the operator drops on an event that VV did not have is logged as a miss and reopens the cell.

| Enforced by VV | Advice in the manual |
|---|---|
| Capture carries event, source and run (VV made the request, so it knows) | Which phrasing works on which site |
| Cell state, counts, handoff text: computed | Borderline identity judgement |
| Next work order, lease, expiry | Order of probes inside one order |
| Controlled family list; no free-text status | Site quirks (kept as data rules) |
| Per-host pacing, budgets, block records | When to suggest a new family |
| Import is never gated on coverage | |

**Paperwork cost.** The agent makes three kinds of call: `next work`, the tool calls that order names, and optional `lead` or `note`. No receipts, no status edits, no reports. The 41 one-off marker scripts have nothing to write.

</topic>

<topic id="calendar-and-uncertain-dates">

## Calendar and uncertain items

- **Announced appearance** becomes a planned event (name, place, time, status). Reuse the status ladder of the operator's existing timeline skill: announced, confirmed, changed, postponed, cancelled, occurred. A weekly check re-reads every open plan.
- **Dig windows** are created with the event: day 1 (official, press, previews), day 7 (fan accounts, fancams, Instagram), day 30 (blogs, forums, galleries), day 180 (re-uploads, archive drops). That fan uploads arrive late is the operator's observation; web confirmation UNVERIFIED.
- **Catch-up** is one strip of overdue windows with count and age. Overdue windows on one event merge into one order.
- **Recurring shows** are a series with a weekday pattern. VV creates "expected, unconfirmed" placeholders only inside an active promotion period; an agent confirms the line-up or dismisses it. A tour is a parent with one event per date.
- **Uncertain dates**: every event stores earliest and latest day plus a precision (day, month, year, range, unknown). The timeline draws a bar instead of a dot. Unknown-date items sit on a side shelf inside their era, optionally anchored "after A, before B".
- **Three separate facts**: date precision, confidence (confirmed, probable, unverified), disclosure (public, or details not published). An undisclosed shoot has an unknown event date and an exact publication date; both are kept.
- **Found-first events** (photo clusters with no label) start `unverified` and create no dig work until labelled or identity-confirmed.
- **Age at capture** is a range derived from the date range; filters default to the cautious end.

</topic>

<topic id="operator-workflow">

## Operator workflow

- **Daily, five minutes**: a Today strip. New images per subject, holds that need the operator (for example a sign-in), thin cells, overdue windows.
- **Weekly, thirty minutes**: look ahead on the calendar, glance at the grid, read the miss log, set priorities.
- **Steering**: pin or boost a subject, era or event kind; Depth and Flow dials; pause a host; drop a URL into "I found this".
- **Seeing depth**: a heatmap, rows are events, columns are families, colour is state, number is found against expected. Clicking a cell opens a drawer with the trail: queries run, accounts walked, pages reached, new against known, checker result. No cards needed.
- **Review of images stays in Facial**; VV shows a light result view per event.

</topic>

<topic id="facial-and-frame-lane">

## Facial and the frame lane

VV: find, fetch, exact de-duplication, size probe, neutral naming, provenance. Facial: identity, quality, near-duplicate decisions, keep/review/cull, operator review. The join key is the file fingerprint (sha256). Hand over per-subject batches under 20,000 files (Facial's dedupe cap). Rename once, before hand-off, never after (Facial notes are path-keyed). Rejects flow back as per-source precision: a source with many wrong-identity results is switched to per-image identity checking.

Frame lane: VV's existing archivers find and download the video and link it to the event. Then: a sparse sample across the whole duration, sharpness and scene-change filtering on CPU, identity check of the sample in Facial, and a dense grab only on the time ranges where the subject appeared. A video is rejected only on sample evidence, never on a thumbnail. Frames go into sharded folders with video ID and timestamp recorded, and are counted separately.

</topic>

<topic id="migration">

## Migration

1. **Inventory in place**, read-only, low priority, resumable: fingerprint every file in the old lanes once.
2. **Adopt ledgers as hints**: old rows become capture records with whatever source facts exist (0007 has a direct URL on 8,623 of 8,626 rows). Old job ID and old filename are kept inside VV only. Where ledgers and folders disagree (0007: 4,105 files, 5,989 rows, 4,525 in state), files on disk win.
3. **Fresh timeline** by the new method. The 456-row registry and the Obsidian notes enter as candidates, not truth.
4. **Attach images to events**: by event ID (92 rows), then post date, then recorded event date. The rest go to the undated shelf. No image is dropped for lacking an event.
5. **Grid starts honest**: old images count as yield and as seen-memory; no cell starts `dug`.
6. **Roster and site knowledge** (21 accounts, original-size URL rules, pacing, dead ends) import as data.
7. **Physical reorganisation is a separate, later step per job**, on operator approval, with a dry-run report and an undo journal. Never delete. `.facial` folders, scripts and cookie files are untouched.

Jobs 0004 to 0006 have thinner provenance: adopt accepted images, then restart digging.

</topic>

<topic id="pendulum">

## Stopping the pendulum

The old loop had no stored state, so prose tried to steer it. Four structural fixes:

- Capture and coverage are separate counters. Coverage never blocks import; it only blocks closing a cell.
- **Flow dial**: when unreviewed stills pass a cap, VV hands out review preparation instead of dig work.
- **Depth dial**: saturation threshold and check rate, as numbers with history.
- **Rule budget**: a failure becomes a check, a setting or a data rule. A new paragraph is the last resort and the manual section has a fixed size.

</topic>

<topic id="walk-through">

## Walk-through: one fan sign

1. The event sits on the timeline from a schedule import: exact date, confirmed. VV opens nine cells and estimates 150 stills.
2. Sweep had already walked 21 fan accounts: 64 images landed here by post date.
3. VV deals the fan-account cell to agent A. The discovery probe finds three unknown accounts; VV walks them for all events: +41 here.
4. Press cell: 12 articles, 38 originals. Video cell: 23 fancams registered and sampled.
5. Forum cell: host refuses. State `blocked, needs sign-in, retry in 6 h`. It is not counted as dug.
6. Fan-account cell saturates and turns `dug`. Video cell is thin (23 against about 50).
7. Agent B checks blind, finds 28 with 9 shared. Estimate about 72. Cell reopens; the miss is logged.
8. Day 7 and day 30 windows add 22 late images.
9. Hand-off: 187 stills. Facial keeps 121; the cells now show kept numbers.
10. The operator sees one row of nine coloured cells and can open any trail.

</topic>

<topic id="gaps-qol-names">

## Gaps, wins, names

**Gaps**
- Timeline-first can stall imports (it did, spec v22 to v23). Use a floor, then Sweep.
- Events do not cover selfies, ads, scans or pre-debut photos. Add month buckets so the grid has no holes.
- "Every website" has no end. Use the family list per subject type plus a discovery probe.
- Group events serve several subjects. Dig once, split by identity in Facial.
- Blocks cannot be dug through. An honest `blocked` state beats a false `dug`.
- Fan content gets deleted; add archive look-ups as a family and record capture time.
- Review capacity is the real limit, not scraping speed.
- A second event store already exists (Obsidian notes read by Facial's Timeline tab; vault contents NOT_INSPECTED). One owner is needed.

**Quality-of-life wins**: "I found this" box; hold strip with reason and next attempt time; per-source scorecard; event merge and split; queue preview the operator can reorder; calendar feed import; era and age-at-capture filters; one-button catch-up.

**Names** (existing pages are named plainly, so stay plain): **Sourcing Desk** (recommended), Dossier, Chronicle, Scout, Collection Planner.

</topic>

<topic id="failure-scenarios">

## Failure scenarios

| Scenario | Mitigation |
|---|---|
| Yield estimates wrong, flags flood | Sorted and capped list; waivers tune the estimate |
| Wrong events pollute the timeline | Found-first events stay `unverified`, no dig work |
| Block cascade | Per-host budget and cooldown; dealing skips that family |
| Agent dies mid-order | Lease expires; VV resumes from its stored cursor |
| Grid writes overload the database | Grouped writes and a roll-up table, per VV's past lessons |
| Wrong attachment in migration | Undated shelf instead of a guess; confidence recorded |

</topic>

<topic id="resolved-and-operator-questions">

## Settled inside the team

VV computes "done"; coverage never gates import; the stop rule is the six conditions; late uploads are handled by dig windows; uncertain dates are a range with a precision; frames and stills have separate lanes and counters; old "exhausted" claims earn no credit.

## For the operator

1. You already keep idol timelines in Obsidian. Should VV take them over as the working calendar? *Default: yes; the notes stay as a readable copy.*
2. Dig again 1, 7, 30 and 180 days after an event? *Default: yes.*
3. How thorough by default? *Default: stop when three tries in a row find almost nothing new and a second agent finds little extra.*
4. Pause digging when the review pile is large? *Default: at 2,000 unreviewed stills per subject.*
5. Keep downloaded videos after frame grabbing? *Default: keep, within a disk limit you set.*
6. Old jobs: register in place now, reorganise folders later with your approval? *Default: yes.*
7. Dig group events once for all members? *Default: yes.*
8. Which old job first? *Default: 0007.*
9. Feature name? *Default: Sourcing Desk.*

</topic>

<topic id="sources-and-rejected">

## Sources

1. Anthropic, harnesses for long-running agents: https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents — agents "declare the job done"; a list where everything starts failing. Taken: grid starts untouched.
2. Bhatnagar 2026 (preprint, one author): https://zenodo.org/records/21698264 — completion decided by a checker; up to +14.9 points mid-range, none for the strongest model. Taken: W3.
3. Advani 2026: https://arxiv.org/abs/2606.09863 — LLM judges reach at most 0.65 AUROC on false success. Taken: compare finds, not reports.
4. Tang et al. 2026: https://arxiv.org/abs/2605.29442 — inaccurate self-reporting is a growing share; 91% of fixes need the user. Taken: "I found this".
5. US Army FM 34-2 Appendix A: https://irp.fas.org/doddir/army/fm34-2/Appa.htm — requirements x collectors matrix, tasking list per collector, responsiveness tracked. Taken: W2, W4, source scorecard.
6. Archive-It scoping, NCSU guide plus search summaries: https://ncsu-libraries.github.io/web-archiving-docs/scoping — per-seed frequency, test crawl, patch crawl after QA. Taken: W7, reopen on a miss.
7. Browsertrix: https://docs.browsertrix.com/user-guide/workflow-setup/ — hard page, time and size limits; a schedule does not stack on a running crawl. Taken: limits per order, merged windows.
8. ArchiveBox: https://github.com/ArchiveBox/ArchiveBox/wiki/Scheduled-Archiving — re-runs a source each time. Taken: explicit seen-memory.
9. Stopping rules (abstracts and search summaries only): https://arxiv.org/abs/2106.09871, https://arxiv.org/abs/2404.01176, capture-recapture in literature searching (PMC3082794), Cochrane "diminishing returns". Taken: saturation rule; overlap estimate as a flag.
10. Calendar seeds (search summaries; terms UNVERIFIED; no API found): https://www.soompi.com/article/1797016wpp, kpopofficial.com monthly schedules, https://www.smartcalendars.ai/en/feeds/k-pop-tour-dates-2026.
11. In-house `maintain-kpop-member-timelines` skill (SKILL.md, schemas, weekly task). Taken: plan status ladder, time precisions, separate occurrence and publication time.

Not reachable (403 or 404), so UNVERIFIED: Fanlore K-pop Fansite page, kpopping calendar, Berkeley Protocol PDF, Archive-It help pages. How fan archives organise by date is known here only from the lived evidence (date-coded event IDs).

## Rejected

More prose rules (nine patches did not hold); agent-typed status with evidence fields (still self-report, 458 key variants); an LLM judge reading transcripts (source 3); inventory-first (spec v28 over-reaction); fixed per-event quotas as gates; exact recall percentages from overlap (model-dependent); whole-video dense extraction by default; a third event store; restarting old jobs from zero.

</topic>
