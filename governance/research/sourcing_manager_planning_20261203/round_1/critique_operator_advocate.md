---
file_id: sourcing-manager-planning-20261203-round-1-critique-operator-advocate
file_kind: critique
updated_at: 2026-12-03
round: 1
reviews: round_1/SYNTHESIS.md (draft_v1)
authority: none (planning input)
---

<topic id="verdict" summary="One-paragraph judgement from the operator's chair">

# Verdict

The thinking is sound and the operator's two real pains (shallow digging, rebuilt tools) are answered. The draft fails this person in three ways: it is a bible (681 lines, 19 sections, about 70 named terms), the enjoyable parts arrive late (first real picture in packet five, the Media Library they called "dire" in packet sixteen), and "what did the agents do, and is it good" is spread over five places. Nothing below was built or run; everything is judged from the draft text.

</topic>

<topic id="walk-through" summary="First hour and a normal week, where the operator gets lost">

# Walk-through

**First hour.** They open one page with six tabs (Inbox, Calendar, Subjects, Sources, Gallery, Activity) plus a status strip. The Calendar offers four views; the Gallery four modes with letter keys (G, E, C, N, P, T). Coverage is a bar of eight segments in six states drawn with `. : # x ~ -`. To read one event they must grasp cell, family, thin, partial, hold and stop reason. They get lost at "Sources" (a matrix), bored at Activity (a log), stuck at the first hold whose fix is not a button.

**Normal week.** The draft's rhythm (five minutes daily, thirty weekly) is right. But the daily view (Today strip) lives inside Inbox, the weekly view is a grid of codes, the "miss log" is another list, and two "dials" (Depth, Flow) ask them to tune a machine they do not understand. Ticking 456 "unconfirmed" events one by one is a chore nobody will do.

**What they should never have to understand:** cells, probes, captures, leases, receipts, recipes, profiles, routes, the six closing conditions, any code in backticks.

**Word count.** Section 2 has 19 words, plus 7 states, 11 stop reasons, 8 stages, 8 hold reasons, 2 dials, 4 "unplaced" reasons, 9 tag kinds: about 70. "Lane" means three things (page tab, calendar view, frame pipeline). The operator-facing list should be ten: **Subject, Event, Source, Picture, Tag, Note, Favourite, New, Dug** (Not started / Partly / Dug), **Waiting** (with a sentence saying for what).

</topic>

<topic id="ten-changes" summary="Ranked changes that most improve the plan for this person">

# The ten changes, ranked

1. **Split the document in two.** A two-page "For you" part with pictures, and everything else as reference. See `final-document-shape`. This is the direct answer to "don't make a bible out of it".

2. **Put a picture they enjoy in the first build.** Today: seams (twelve crates), calendar, gallery, then adoption; 0359 promises a "real grid" but the pictures to fill it arrive in 0360. Proposed order: 0356 decisions plus a clickable mock; then seams trimmed to what the gallery needs, with the gallery and viewer shown over images VV already holds or over job 0007 registered in place; then favourites, notes, tags, hide (cheap, used daily); then calendar with quick add; then coverage. Not sand: the gallery still stands on the media address and item record, so T1 (is a captured picture a library item) must be settled inside 0356. UNVERIFIED by me that existing library images can be served this way; the architecture role should confirm.

3. **One landing screen: "While you were away".** Replace Inbox + Today strip + Activity + miss log as separate stops with one top screen: three plain lines ("Agents dug 12 events. 9 look complete, 2 probably have more, 1 is waiting for you: sign in to X"), a strip of the best new pictures per event, and one button per thing that needs them. Activity and the grid become "Details". The "while you were away" digest is one bullet in section 13; it should be the front door, and present from the first packet in which agents can change anything.

4. **One colour per event, not eight segments.** At a glance: grey not started, amber partly, green dug, red mark waiting on you, plus "87 pictures". The segmented bar and the trail drawer appear on click. Add one sentence for "why is this not green" ("fansites walked to the end; forums blocked"). Show found against expected as words: "probably more out there".

5. **Give them the push button.** They are tired of pushing agents in chat. Put **Dig deeper** on any event, subject or source, and **I found one you missed** (the existing "I found this" box) beside it. Replace the Depth and Flow dials with one three-step "How thorough" setting and an automatic, visible pause ("waiting: 2,000 pictures unsorted").

6. **Make the gallery a collector's gallery.** Present: person, event, source, tags, favourite, compare, undo. Missing, add: **Hide** (one key, soft, undoable; junk and wrong person leave the view without a trip to Facial); pictures Facial rejected hidden by default with a toggle; **Rest of this post** and **Everything from this source** as one click from any picture (free from existing records); **Looks like this** (the 64-bit perceptual hash already planned gives near-matches at no GPU cost; say plainly it finds near-copies, not "same outfit"); **era as a date span on the calendar**, not a hand-applied tag; hand-made **albums** (saved views are filters only); drag a picture onto another event to fix a wrong placement; full-screen slideshow; copy or drag out to another app. Every shortcut key also needs a visible button.

7. **Notes literally under the picture.** The operator said "under images". The draft puts the note in a side panel. In the viewer the note sits below the image; in the grid an optional one-line caption.

8. **Tell the opaque-name consequence in plain words, and give a way back.** Say it once, up front: "You will not be able to open the folder in Explorer and find Karina. If VoxVulgi is broken, your pictures are a pile of unnamed files until the backup is restored." Then offer **Make a readable copy** from any selection, event or album: `Karina/2024-11_MMA_red_carpet/001.jpg` in a place they choose, listed in VV so it can be removed later. Also: the nightly mapping file "beside the store" reveals everything the names hide. Whether that matters depends on why the operator wants opaque names, which nobody asked (question 3).

9. **Adding an announced appearance must survive a sloppy line.** The quick-add line is good if it is forgiving: missing time or place is fine, parsed parts show as chips before saving, and a failed parse falls back to four small fields. Add **paste a screenshot** of the announcement (announcements are often images). State what happens when no agent is running after "paste the link". Add a day-before reminder, an "On today" line, and a calendar feed out to their phone. Show a cover picture on each event in month view. Bulk-confirm pre-filled events.

10. **Protect the operator's screen.** D5 has agents drive the operator's own running app. The bridge has a navigate command that switches the active page. The plan must state that agents never move the visible page while the operator is using it, and that new results never reshuffle (already said). UNVERIFIED whether any planned agent flow navigates the live window.

</topic>

<topic id="rewritten-questions" summary="14 one-line questions with defaults and what each changes">

# Questions for the operator (14)

The draft has 25, and at least seven hold two questions each. Proposed list; "all defaults" is a valid answer.

| # | Question | Default | What changes |
|---|---|---|---|
| 1 | Which name sounds right when you say "open …" and "it is in Karina's …": Sourcebook, Chronicle, Sourcing Desk? | Sourcebook | The label everywhere; cannot change cheaply later |
| 2 | What do you want in your hands first: the nicer picture gallery, the calendar, or agents that dig deeper? | Gallery, then calendar, then digging | Build order |
| 3 | Why should file names be meaningless: so someone looking at the disk cannot tell what it is, or only to keep things neutral and tidy? | Neutral and tidy | If privacy: videos renamed too, backup file protected, readable copies discouraged |
| 4 | May VV make a readable copy (folders named by person and event) when you ask for one? | Yes, only on request | Whether the export button exists |
| 5 | Do you ever type into your Obsidian timeline notes yourself? | No | If yes, VV must read your edits back instead of overwriting |
| 6 | How do you hear about upcoming appearances today (X, Weverse, fan calendars, screenshots, friends)? | X and official notices | Which "add" path is built first; what VV watches for you |
| 7 | May VV read fan accounts through your own signed-in X account, slowly? X could limit that account. | Yes | Without it the best source of job 0007 stays shallow |
| 8 | Where should agents start: newest events working backwards, or pre-debut working forwards? | Newest first, plus anything you pin | Order of work |
| 9 | At group events, keep pictures of the other members too, or only of subjects you added? | Only subjects you added | Disk use and sorting load |
| 10 | Who comes after Karina, and roughly how many subjects in the first months? | Karina, then her group | Subject list design; how much runs at once |
| 11 | May agents work while you are away or asleep, with VV open but minimised? | Yes | Unattended waiting rules; the "while you were away" screen |
| 12 | When agents are stuck waiting for you (a sign-in), do you want a Windows notification? | Yes, only for that | A notification outside the app |
| 13 | Favourite heart only, or stars as well? | Heart only | Gallery filter and sort |
| 14 | Start this beside the work still open in VoxVulgi, or after it? | Beside it | Start date |

</topic>

<topic id="team-decides" summary="Draft questions the team should settle itself, with the decision">

# Decided by the team (tell, do not ask)

| Draft question | Decision |
|---|---|
| 3, 18 first delivery; gallery or tags first | Folded into question 2 |
| 4 old jobs | Register in place, 0007 first; ask about the physical move only when it is real, with a dry-run report |
| 6 slow on purpose | Tell them, with "why is it slow" always visible; there is no faster option inside the boundaries |
| 7 how thorough | Team default; later a three-step setting shown with real examples |
| 8 agent suggestion final | Never |
| 9 pause at 2,000 unsorted | Yes, shown as a visible wait so it does not read as lazy agents |
| 10 frames per video; keep video | 150 / 300; keep the video |
| 11 agents at once | 3 |
| 12 video names | Follows from question 3 |
| 13 unknown dates in age filters; group pictures | Leave out and show the count; consider everyone identified |
| 14 dig windows | Yes (it is their own observation) |
| 15 pre-fill calendar | Yes, with bulk confirm |
| 16 group events dug once | Yes |
| 19 minimised | Folded into question 11 |
| 20 grouping; notice | By event; see question 12 |
| 22 agent remarks beside notes | Yes, marked, with a hide switch |
| 23 dark viewer | Yes |
| 24 local time, Monday | Yes |
| 25 small Facial change | Recommend yes; ask when that packet is real, because it touches another app |

</topic>

<topic id="vocabulary-verdict" summary="Names said out loud; which words are jargon">

# Name and vocabulary verdict

**Said out loud.**

- "Open Sourcebook." "It is in Karina's book." "The Dior book is thin on 2023." Works for a person and a house; gives a per-subject noun. Weak spot: "source" is the agent's concern, not the collector's joy, and the page then contains a tab called Sources.
- "Open Chronicle." "Add it to Karina's Chronicle." Pleasant, but "look in Chronicle for pictures" is odd; it names the timeline only.
- "Open the Sourcing Desk." "Add Karina to the Sourcing Desk." Sounds like an office department; no per-subject noun ("Karina's desk" is wrong).

**Survives: Sourcebook**, spoken as "the book" per subject. Runner-up Chronicle. Rename the Sources tab to "Where from" or keep it under Details to avoid "sources in the Sourcebook".

**Jargon, with the plain word for the screen** (the code may keep its own words):

| Draft word | On screen |
|---|---|
| Cell | nothing; say "MMA, fansites" |
| Source family | Kind of source |
| Platform, route, capture kind | hidden under Details |
| Publication | Post |
| Lead | Link to check |
| Probe | Search |
| Capture | Download |
| Item | Picture / frame |
| Work order | Task |
| Hold | Waiting, with a sentence |
| Suggestion | Agent's opinion |
| Receipt, site profile, recipe | hidden |
| untouched / partial / not_applicable | Not started / Partly dug / Skipped |
| thin | Probably more out there |
| unplaced | No event yet |
| view | Folder for Facial / readable copy |
| Map, Sweep, Check, Hand off, Learn, Watch | hidden; the operator needs only "Dig" |
| Depth and Flow dials | How thorough (three steps) |
| Inspector, Scope, Survey | Details, Showing, (drop Survey) |
| Lanes | Tabs |
| Stop and hold reason codes | one sentence each |

Keep: **Dug** (their own word), Subject, Event, Source, Tag, Note, Favourite, Inbox or "New".

</topic>

<topic id="final-document-shape" summary="What the final plan should look like so it gets read">

# Shape of the final document

**Part 1, "For you" (two pages, at most 600 words, no backticks, no tables wider than three columns).**

1. Top summary: five bullets, at most 120 words: what you get, what you see first, what it costs you (it is slow on purpose; names become meaningless; VV must be open), what changes for agents, what we need from you.
2. Four real pictures, not ASCII: the "while you were away" screen, the calendar, the gallery with viewer, one subject's book. The clickable mock promised in WP-0356 should be made before the operator reads, since they are visual-first.
3. "What arrives when": one line per step, each starting "You will see …". No packet numbers.
4. Three honest warnings in plain words: Explorer will not make sense; deep digs take days; old "done" claims restart as "partly".
5. The 14 questions on one screen, defaults pre-filled.

**Part 2, "How it works" (six pages at most):** the method, the agent commands, migration, delivery table.

**Appendices (separate files, linked):** budgets table, crate map, data model, error and hold codes, risk register, decisions and set-aside list, unverified claims, requirement coverage, round-2 technical questions.

Where the draft is a bible today: the 35-row budgets table, the crate layering, the command and error lists, the 33-row risk register and section 19 all sit in the main flow; the summary points at "section 17" instead of showing the questions.

</topic>

<topic id="missed-quality-of-life" summary="Ideas the team missed and remarks that deserve more weight">

# Missed ideas and remarks to weigh more

- **"Tired of pushing agents."** Beyond rules: a weekly plain report card ("12 events dug, 3 reopened because a second look found more") and the Dig deeper button. Trust is earned by showing the reopen count, not hiding it.
- **"Tired of agents rebuilding tools."** Show the number: "scripts written by agents this week: 0". Risk 3 already counts it; put it where they can see it.
- **"A gallery that is not painful."** The main Media Library switches last (0371). Say so honestly in Part 1, or bring a first slice forward (change 2).
- **"Still SEE what headless agents did."** Pictures first, counts second. Keep every contact sheet an agent looked at one click away (already planned; surface it on the landing screen).
- **"Lose focus after 20 questions."** 14 questions, one line each, answerable with "all defaults".
- Adding a subject in seconds: type a name; agents propose aliases, birth date and starter sources; the operator approves. The draft does not say who types the set-up data.
- A three-step first-run tour with Karina already loaded, and empty screens that say what to do next.
- "On this day" and a shuffle view: small joys that bring a collector back.
- A quick "not her" mark separate from Hide, so wrong-person feedback reaches the per-source record without opening Facial.
- "Today" shown in the event's place and in theirs, so a Seoul evening event is not missed.

</topic>
