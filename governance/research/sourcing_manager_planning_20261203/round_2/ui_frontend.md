---
file_id: sourcing-manager-planning-20261203-round-2-ui-frontend
file_kind: research_report
updated_at: 2026-12-03
role: ui_frontend_researcher
round: 2
authority: none (planning input; code and governance files are canonical)
---

<topic id="what-changed" summary="Changes since round 1">

# UI / front-end, round 2

## What changed since round 1

1. **Milestone 1 is three tabs on pictures VoxVulgi already holds**: Pictures, Calendar, Subjects. No left rail, no side inspector, no Compare, Survey, scrubber, paint mode, tag palette, saved views, month grid or swim lanes. All moved to "later".
2. **Thumbnails: reuse the one that exists.** Round 1 proposed three new tiers. The library already makes and re-makes a JPEG up to 480 px wide per item on demand (`surreal_parity_library.rs:451-493`, `ffmpeg.rs:243`). Version one serves that file through the app media address. No placeholder hash, no 1600 px tier, no new resizer.
3. **No spec change to the Media Library is needed for version one.** The gallery lives on the new page, so `PRODUCT_SPEC.md:674` (list-first) stays until the Media Library itself switches, which is after version one. Milestone 1 needs only an added spec section for the new page and one `build_rules.md` line (a picture tile is not a card). This also removes scope contradiction 18.
4. **Notes sit under the picture**, not in a side panel.
5. **Coverage is one colour per event**; the eight-segment bar is a click away, and only from Milestone 2.
6. **One front door, "While you were away"** (Milestone 2), replaces Inbox, Today strip, Activity and miss log as separate stops.
7. **"Agents never move the operator's view" is false today** (verified, see `operator-view`). It becomes a rule with a bridge change.
8. **Snapshot finding**: the capture call has no `useCORS` (`App.tsx:169-180`) and captures `.app-shell` from the top, up to 16,000 px (`App.tsx:132-167`). A page-level virtual scroller would snapshot blank. The page therefore does not scroll; the grid is the only scroller and fits the window.
9. "Lanes" are called **tabs** everywhere.

</topic>

<topic id="milestone-1-screens" summary="Pictures, viewer, calendar, subject page">

## Milestone 1 screens

```
PICTURES
+--------------------------------------------------------------------------+
| Sourcebook:  [ Pictures ]  Calendar   Subjects                           |
| Showing: [Karina v] [Any event v] [Tag v] [Album v]  (Favourites) (Hidden)|
| Search tags and notes____      Size --o--       Slideshow      87 pictures|
+--------------------------------------------------------------------------+
| [img] [img] [img] [img] [img] [img]                                      |
| [img] [IMG] [img] [img] [img] [img]      one caption line if a note exists|
| [img] [img] [img] [img] [img] [img]                                      |
+--------------------------------------------------------------------------+
| 3 selected | Favourite  Hide  Tag [____]  Add to event  Add to album | Undo|
+--------------------------------------------------------------------------+

VIEWER (fills the window, dark)
+--------------------------------------------------------------------------+
| [<]                       large picture                         [>]  [x] |
|                    wheel = zoom, drag = move                             |
+--------------------------------------------------------------------------+
| Note: [ write here; saves by itself_______________________________ ]     |
| Tags: (outfit: red gown x) (shot: full body x) [+ add]                   |
| From: Karina > MMA red carpet > @fansite_a > open page                   |
| [Favourite] [Hide] [Rest of this post] [Everything from this source]     |
| [ ][ ][#][ ][ ][ ][ ][ ]  12 / 87                 [Slideshow] [Undo]     |
+--------------------------------------------------------------------------+
```

- **Favourite** (heart) and **Hide** (soft; leaves the view, "Hidden" toggle brings it back) are one key and one visible button each. Hide is a view choice, not a Facial verdict.
- **Undo**: a ten-second toast on every change (tag, note, favourite, hide, event, album) plus Ctrl+Z for the session.
- **Tags**: `T` or the visible field; suggestions recent first; chips show all / some / none for a selection. Flat list with kinds; no parents, no palette.
- **Rest of this post / Everything from this source** work in Milestone 1 wherever the library already knows it (per the backend digest, Instagram items carry a post id; the existing library query already filters by source subscription). Whether a "same post" query exists is UNVERIFIED. Elsewhere the button is absent, not disabled.
- **Slideshow**: the viewer advancing by itself; Space pauses.
- **Add to event** is how old pictures reach the calendar in Milestone 1.
- **Albums**: hand-made sets; last slice of Milestone 1 and the first thing to drop if the packet runs long.
- Agent audit: one action per tile (`pictures.open.<id>`); every button above carries an action id; delete is not offered here at all.

```
CALENDAR
+--------------------------------------------------------------------------+
| Karina v      [ Year strip + list ]                         Today: 3 Dec |
| Add: [ karina 14 dec mma seoul_______ ]  -> (Karina)(14 Dec 2026)(MMA)   |
|      Who [Karina] What [MMA] When [14 Dec 2026, time?] Where [Seoul] Save |
+--------------------------------------------------------------------------+
| 2019 ...........................   == pre-debut ==                        |
| 2024 ..o..O..o...o.O.....o..O...   === era name ===                       |
| 2026 ..o..O..o...o.O..[today] *  *     O many  o some  . none  * announced|
+--------------------------------------------------------------------------+
| Tomorrow   MMA red carpet     Seoul 19:00 (11:00 your time)   announced  |
| 2024-11-30 MMA red carpet     Seoul                           87 pictures|
| 2024-10-02 Airport GMP        date roughly known              41 pictures|
+--------------------------------------------------------------------------+

SUBJECT
+--------------------------------------------------------------------------+
| [portrait] KARINA (aespa)   also known as...   born YYYY-MM-DD   [Edit]  |
| Note: [______________________________________________________________]   |
| 456 events | 10,285 pictures | 212 favourites | next: MMA, 14 Dec        |
| [Open calendar]  [Open pictures]  [Albums]                               |
+--------------------------------------------------------------------------+
```

- **Quick add is forgiving**: the line only fills the four fields beneath it, which are always visible. Missing time or place is fine; an unreadable date leaves "When" empty and focused; `12/11` shows both readings to pick. Accepts `14 dec`, `2026-12-14`, `tomorrow`, `12월 14일`.
- **Paste a screenshot**: Ctrl+V of an image in the Add line attaches it to the event as its announcement picture. No text reading in version one; in Milestone 2 an agent may read it and propose the fields, shown as a suggestion to approve.
- **Era** is a named date span drawn as a band on the year strip; clicking it sets the Pictures date range. It is not a tag.
- **Reminders**: an "On today / Tomorrow" line at the top of the page, in the event's local time and the operator's. A Windows notification is a Milestone 2 option (operator question).
- Milestone 1 year strip shades by picture count only. Dug colours appear in Milestone 2, when VoxVulgi has measured something (L3).
- Events read from the Obsidian vault are shown read-only with a small "from your timeline" mark (L6).

</topic>

<topic id="milestone-2-screens" summary="While you were away, coverage colour, Dig deeper, How thorough, readable copy">

## Milestone 2

```
WHILE YOU WERE AWAY                                     since yesterday 22:10
+--------------------------------------------------------------------------+
| VoxVulgi dug 12 events. 9 look complete, 2 probably have more,           |
| 1 is waiting for you.                                                    |
+--------------------------------------------------------------------------+
| ! Waiting: Instagram wants you to sign in.            [Open sign-in]     |
| ! Waiting: 2,000 pictures not yet sorted in Facial.   [Send to Facial]   |
+--------------------------------------------------------------------------+
| (green) MMA red carpet      12 -> 87 pictures   [img][img][img][img] [See]|
| (amber) Airport GMP          0 -> 41 pictures   [img][img][img][img] [See]|
|         fansites walked to the end; forums refused us    [Dig deeper]    |
| (grey)  Fan sign 2 Dec      not started                  [Dig deeper]    |
+--------------------------------------------------------------------------+
| I found one you missed: [ paste a link__________ ]                       |
| How thorough: ( Quick ) (*Normal*) ( Everything )     [Pause all] Details|
+--------------------------------------------------------------------------+
```

- **One colour per event**: grey Not started, amber Partly dug, green Dug, red "!" Waiting. Green only when VoxVulgi itself measured the end. A blocked source, or a search that found nothing, stays amber with one sentence saying why. Colour is always paired with the word.
- **Dig deeper** on an event, a subject or a source. It queues VoxVulgi's own jobs (L2) and answers at once: "Queued 3 sources; first results in about N hours" (the estimate comes from workflow's arithmetic).
- **How thorough**: one three-step setting with a plain consequence under each step. Its meaning is workflow's.
- **Make a readable copy** from a selection, event, album or subject: pick a folder, preview `Karina/2024-11_MMA_red_carpet/001.jpg`, see count and size, run as a job; copies are listed so they can be removed. It ships in the packet that stores the first opaque-named file. Plain wording for the operator: "You will not be able to open the folder in Explorer and find Karina. If VoxVulgi is broken, your pictures are unnamed files until the recovery copy is rebuilt."
- **Drag a picture onto another event**, and **Not her** as a Hide reason that reaches the source record, arrive here.
- "Details" opens the full list of what ran and the per-source breakdown. It is never the first thing shown.

</topic>

<topic id="thumbnail-numbers" summary="Numbers proposed to runtime">

## Thumbnail numbers (for runtime to confirm)

| Item | Version one |
|---|---|
| Tile file | Existing JPEG, up to 480 px wide, keyed by item id, in the existing local cache folder |
| Delivery | App media address by item id; replaces one IPC call and base64 per tile (`surreal_desktop_commands_library.rs:66-83`) |
| Viewer | The original through the existing `media_asset_allow` call, once per opened picture |
| Tile size slider | 120 to 360 px (the file is 480 px wide) |
| Workers | On view 2. Background none in Milestone 1; in Milestone 2 one worker, at most 5 a second, for newly saved pictures only, yielding to imports |
| Requests | Start after 120 ms without scrolling; at most 8 in flight; cancelled when a tile leaves |
| Speed, stated honestly | A screen whose files exist: under 1 s. A first-time screen needs one ffmpeg run per tile; my estimate is 4 to 10 tiles a second, unmeasured. The spike measures it. |
| Cache cap | Stays 512 MiB / 45 days in Milestone 1 (`library.rs:317-318`). A setting in Milestone 2; I propose 2 GiB, runtime sets the number after checking free space |
| Never | Bulk generation, generation on the NAS, a tile per frame |

Open for runtime: the existing "ensure thumbnail" runs ffmpeg inside a store call; whether that holds a store permit while ffmpeg runs is NOT_INSPECTED and must be settled before the media address calls it from two workers.

Spike before the Pictures packet (scope S2): 200 tiles through the media address on an isolated headless profile; handler sends the window origin; add `useCORS: true` to the capture call; the snapshot must contain picture pixels; count repeat requests when scrolling back.

</topic>

<topic id="operator-view" summary="Agents never move what the operator is looking at: verified state and rule">

## The operator's view

Verified in source:

- `POST /agent/navigate` is declared without the bridge token (`surreal_desktop_bridge.rs:71-74, 88`); its handler checks neither token nor headless mode (`lib.rs:463-524`) and the page switches (`App.tsx:3583-3599`).
- `POST /agent/snapshot` is declared without the token (`surreal_desktop_bridge.rs:89`) and can set the page scroll position (`App.tsx:3620-3623`).
- `POST /agent/ui_action` needs the token (`lib.rs:908-921`) and is on by default on the normal app (`lib.rs:939-943`).

So today any local caller can move the operator's page. Required, owned by agent tooling under L8: on the normal profile these three routes are refused to sourcing tokens; sourcing agents use data commands only. All UI proof for builds runs on an isolated `--agent-headless` profile.

Rules the page itself keeps:

1. No agent event changes tab, scroll, selection, focus or opens the viewer.
2. New results show as a "75 new" pill and changed counts; nothing reshuffles under the cursor.
3. A note being typed is never replaced by a refresh; "Saved" appears only after the store confirms.
4. Nothing agent-caused opens a dialog or a notification that takes focus.

</topic>

<topic id="v13" summary="The 19 tests that read LibraryPage.tsx as text">

## V13: the 19 tests

Confirmed: 19 files in `product/desktop/tests` read `src/pages/LibraryPage.tsx` (43 references). Read by excerpt, not line by line.

| Group | Files | What they pin |
|---|---|---|
| Media Library block or its shared query (7) | `mediaLibraryCanonicalQueryContract`, `subscriptionVideoLifecycleContract`, `wp0298ProjectionFreshness`, `providerMetadataContract`, `revealMediaTruthfulnessContract`, `causalFreezeDiagnosticsContract`, one test in `retryStopRules` | Every filter goes to one full-set query; selection toolbar wording; deleted-file options; paging wiring; request ids on library calls; reveal falls back to the clipboard; delete only through the checked path |
| Archiver tabs only (12) | `agentUiAuditContract`, `browserCookieSourceContract`, `canonicalDownloadTracksContract`, `cohesiveWorkspacesContract`, `dbStartupContentionContract`, `freezeContainmentContract`, `optionsSettingsRegistry`, `subscriptionLifecycleContract`, `wp0340SubscriptionProjection`, `wp0341SubscriptionLoading`, `youtubeLibraryTargetContract`, `youtubeSingleHistoryContract` | Video, Instagram and TikTok tabs, subscriptions, presets, sign-in removal |

Four assertion styles, which decide the later split:

1. **Text present** (most). Re-point to the new file when code moves.
2. **Text absent** ("page must not contain X", for example the removed cookie fields). These pass by themselves once code moves elsewhere, so the guard silently disappears. Each must be re-aimed at every file that could hold the text.
3. **Cut out and run**: three files parse the page and execute a named piece (`canonicalLibraryPredicates`, `saveSubscription`, elements found by attribute). The names and the surrounding variable names are part of the contract.
4. **Order and count**: one test requires one callback to be declared before another; others count exactly three occurrences.

Consequences:

- Milestones 1 and 2 do not touch `LibraryPage.tsx`; none of the 19 moves.
- The Media Library, Instagram gallery and TikTok list share one filter function, so the Media Library cannot be lifted out alone without splitting that function first. This is a reason to keep the switch after version one.
- Favourites: to keep one truth without editing the big page, the new Pictures tab reads and writes the existing favourites preference in Milestone 1; the move into the store happens with the switch. If data model wants favourites in the store sooner, the old page needs a small adapter and the test's `mediaFavorites` name must stay.
- Existing files Milestone 1 does edit: `App.tsx` (page list, restore, mount, one nav button, `useCORS`), `lib.rs:477-487` (page list), the manual. At least eleven further test files mention `App.tsx` (their assertions are NOT_INSPECTED); run them in the first packet.

</topic>

<topic id="critics" summary="Answer to each critic point in this area">

## Critic points

| Point | Answer |
|---|---|
| Advocate 2 picture first; 3 landing screen; 4 one colour; 5 push button; 7 note under picture; 10 protect screen | Accepted, as above |
| Advocate 6 collector's gallery | Accepted and placed: Milestone 1 favourite, hide, undo, slideshow, rest of post, from this source, era band, albums; Milestone 2 readable copy, drag to event, Not her; later "Looks like this" |
| Advocate 9 quick add | Accepted; calendar feed to the phone and cover pictures in a month view are later |
| Advocate: every key needs a button; tabs not lanes; plain words | Accepted |
| Red team: cut lanes view, Survey, Compare, palette, paint, parents, saved views | Accepted |
| Red team 12: page shows scraped text with no content policy | Milestone 1 shows only the operator's text and existing titles, as plain text. Scraped captions wait for architecture's content policy |
| Red team: filter counts unproven at 3 M rows | Fixed filter set only (subject, event, tag, album, favourite, hidden, date range); count for the current view only |
| Scope: thumbnails tree against cache (16); spec timing (18) | Resolved in `what-changed` 2 and 3 |
| Scope: gallery grid + viewer first; calendar list + year strip first | Accepted |
| "Looks like this" | Later. It needs a fingerprint of every picture, which is a pass over the library. It finds near-copies, not "same outfit" |

</topic>

<topic id="vocabulary-and-later" summary="Operator words, later list, questions">

## Operator vocabulary

**Subject, Event, Source, Picture, Tag, Note, Favourite, Album, Hidden, New, Dug** (Not started / Partly dug / Dug), **Waiting** (always with a sentence saying for what). "Book" comes free if the name stays Sourcebook ("Karina's book"). Nothing else appears on screen outside "Details".

## Later (not in version one)

Month grid, swim lanes, Compare, Survey, date scrubber, paint mode, tag palette, tag parents, saved views, search across notes beyond the current view, "Looks like this", calendar feed, first-run tour, text reading from screenshots, placeholder hashes and a second thumbnail tier, switching the main Media Library and splitting `LibraryPage`.

## Questions for the operator

1. Favourite heart only, or stars as well? Default: heart only.
2. When VoxVulgi is waiting for you (a sign-in), or an event is tomorrow, do you want a Windows notification? Default: yes, only for those two.
3. Big viewer on a dark background? Default: yes.

</topic>
