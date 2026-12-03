---
file_id: sourcing-manager-planning-20261203-round-2-agent-tooling
file_kind: research_report
updated_at: 2026-12-03
role: agent-tooling designer
round: 2
---

<topic id="what-changed" summary="Changes since round 1">

# Agent tooling, round 2

## What changed since round 1

- **16 commands become 5.** The four network commands leave the agent surface: VoxVulgi runs listing, walking, fixed queries and fetching itself (L2).
- **Agents close nothing.** `close` and `EVIDENCE_MISSING` are gone. Everything an agent hands in is a suggestion (L3).
- **`registry.upsert` is gone.** Agents cannot write subjects, events, sources, aliases or windows directly.
- **No VoxVulgi contact sheet in version one.** Facial and CUI Studio each already have a CPU renderer.
- **One token becomes a seat key per agent**, limited to the five commands, with the actor name taken from the key.
- **Agents never navigate.** Round 1 let agents use `navigate` and snapshots to show results; that is withdrawn.
- **Receipts stay files** (L9). The round 1 request for receipt rows is withdrawn.
- **Adopt, reconcile, hand-off, annotate** are not agent commands. Adopt is operator-started; the hand-off is workflow's neutral manifest.
- **Manual chapter: 9 topics become 4. Error codes: 14 become 8.** The client stays, smaller, and arrives with the first agent packet of Milestone 2.

</topic>

<topic id="verified-facts" summary="V8 bridge and V12 CUI Studio sorter, with file and line">

## Verified in source (read-only)

Paths: `T/` = `product/desktop/src-tauri/src/`.

**V8, bridge**

| Question | Finding | Evidence |
|---|---|---|
| What one token reaches | Everything behind `/agent/command`: 30 reads, about 50 queue writes, 4 exports, 16 dotted reads, 9 dotted writes; also `ui_audit` and `ui_action`. No per-command scope. | `T/surreal_desktop_bridge.rs:13-53, 454-474`; `T/surreal_desktop_bridge_manual.rs:18-27` |
| Where the token lives | One per process, plain text in `agent_bridge.json`; any program of the same Windows user can read it. | `T/lib.rs:236-265` |
| Destructive or hard to undo | `instagram_subscriptions_delete`, `tiktok_subscriptions_delete`, `image_subscriptions_archive`, `subscription_videos_exclude`, `jobs_cancel`, `jobs.purge_terminal_history` (typed confirmation), `downloads.pacing`. Exports write to a caller-given `out_path`. `jobs_enqueue_import_local` and `media.import_local` read a caller-given path. | bridge `:27, 36, 38, 43, 608, 619, 673`; manual `:303-330, 364` |
| Actor identity | `actor_id` is a request field, 1–80 characters, shape-checked only, not tied to the token. Underscore commands do not store it. The receipt key is sha256(actor, operation), so a new actor name is a new namespace. | bridge `:462-466`; manual `:374-376, 401-404` |
| Routes with no token | POST `navigate`, `snapshot`, `dump`, `freeze_event`, `freeze_dump` on the normal profile. Every reply sends `Access-Control-Allow-Origin: *`; only Content-Length is read from headers, so no Origin or Host check. | bridge `:88-90, 95-96`; `T/lib.rs:324-339, 372` |
| Does `navigate` move the operator's page | Yes. It emits `agent-navigate` with no headless check; the page calls `switchPage` and scrolls. A snapshot with `scroll_top` sets the content scroll. `ui_action` acts on the mounted window. | `T/lib.rs:463-534`; `product/desktop/src/App.tsx:3583-3606, 3620-3623` |
| Normal app minimised | No start-minimised, tray or background start exists. A normal start always shows and focuses the window; hidden starts are only the isolated profiles. `agent_background` is in bridge state but nothing sets it. The operator can minimise by hand. Bridge and job workers are Rust threads, and WebView throttling is switched off, so store-only commands do not depend on the window. Not proven by a run. | `T/surreal_desktop_mode.rs:2005-2007, 2344-2348`; `T/lib.rs:202, 454, 6944`; `tauri.conf.json:16-23` |

NOT_INSPECTED: retention of `diagnostics/agent_operations` files; snapshots while minimised (sourcing commands do not use them).

**V12, CUI Studio sorter** (`cui-studio/README.md:277-362`, `codex.md`)

- Call: `cui-studio.exe --headless-request request.json --headless-receipt receipt.json`; receipt `{updated_at, kind, ok, result, error}`; no window, no GPU lane (README `:362`).
- Input is a folder: `sort.open` with `sourceDir`, `outputDir`, `batchName`, or `person` and `packet`. Originals are only read; copies are renamed `<batch>_<bucket>_<number>` (`:279`, `:362`).
- Read back: `sort.select` (`batchDir`, `buckets`) returns only copies the operator confirmed, with sha256. The person record `person-photos.jsonl` is keyed by sha256 (`:325`, `:362`).
- Tool decisions through `sort.assign` are suggestions until the operator confirms (`:289`).
- No provenance import was found in these docs. A CPU contact-sheet renderer exists: `contact_sheet.preview` / `.export` over absolute paths (`:256-271`).
- Rule CODEX-QUIET-001 to 006: any launch path must be proven quiet before use (`codex.md`).

Hand-off that follows: VoxVulgi produces a folder plus the neutral manifest keyed by sha256 (workflow owns the format). The Sorter opens the folder; decisions return through `sort.select` by sha256. VoxVulgi does not start CUI Studio in version one. NOT_INSPECTED: exact behaviour of `sort.person_folder`.

</topic>

<topic id="critic-responses" summary="Each critic point aimed at agent tooling">

## Critic points

| Point | Answer |
|---|---|
| Red team 1: agent controls the inputs of "dug" | Accept. No agent write changes a roster, family, window or alias. A suggestion that adds work applies at once; one that lowers work waits for the operator's tick or VoxVulgi's own repeated measurement. "Nothing found" is stored as a remark and closes nothing. |
| Red team 3: agents are the clock | Accept (L2). Tasks are judgement only. |
| Red team 7: one all-powerful token, self-declared actor, path inputs, navigation | Accept. Seat keys, actor from the key, no path parameter in any agent command, no navigation. |
| Red team 12: untrusted leads, token-less POST, no Origin check | Accept. Suggestions carry `evidence_url` and are marked untrusted. `navigate`, `snapshot`, `dump` must require the full token. The Origin check is runtime's. |
| Red team small: expiry checked only at next claim | Accept. Expiry is a time compared when read. |
| Scope 7, contradiction 7: receipts | Accept. Existing receipt files. |
| Scope 8, contradiction 10: sheets and suggestions as a third sorter | Accept. Cut. |
| Scope: nine commands first | Change. Five. |
| Contradiction 8: what one order is | Resolved. A task is one judgement question. Sweeps are VoxVulgi jobs, not tasks. |
| Contradiction 9: "coverage has no write command" against operator waiver | Resolved. Agents have none; the operator's controls are window actions under the full token. |
| Operator advocate 10: protect the screen | Accept; verified above. |
| Operator advocate vocabulary | Accept. Manual and commands say task, link, opinion. |

</topic>

<topic id="command-set" summary="Five commands for Milestone 2, task kinds, what happens to a suggestion">

## Command set for Milestone 2

| Command | Purpose | Key parameters | VoxVulgi records | Net |
|---|---|---|---|---|
| `sourcebook.status` | Counts, my tasks, what is waiting; `--for operator` gives plain lines | scope, fields | nothing | L |
| `sourcebook.lookup` | Read subjects, events, sources, links, pictures | kind, filter, fields, limit, cursor | nothing | L |
| `sourcebook.task.next` | Take one judgement task; the claim expires | kind? | seat, task, expiry | L |
| `sourcebook.task.answer` | Hand in suggestions for a task; `--more` keeps it, `--give-up` frees it | task, rows | each row as a suggestion with seat and operation | L |
| `sourcebook.suggest` | Hand in a suggestion outside a task | rows | same | L |

Reused: `operation.get` (own operations), `GET /agent/health`, `state`, `capabilities`, `manual`. No agent command reaches the network or takes a file path; the client reads `--from-file` locally and sends rows in the body (128 KiB cap, about 200 rows).

**Task kinds** (all judgement, created by VoxVulgi from measured state; workflow owns the rules):

| Kind | Question | Answer rows |
|---|---|---|
| `find_sources` | VoxVulgi's own sweep found little here. Who else published? | `source`, `link`, `remark` |
| `place` | These pictures, links or old labels have no event. Where do they belong? | `placement` |
| `check_source` | Eight sample pictures of this source: right person, mixed, wrong? | `opinion` |
| `read_page` | VoxVulgi fetched this thread and extracted nothing. Which links matter? | `link` |

**What happens to a row:**

| Row | VoxVulgi does |
|---|---|
| `source` | Test-walks one listing page under its own budget, records what it measured, adds it to the roster (more work is safe) |
| `link` | Queues it for its own crawler |
| `placement` | Applies it, marked as an agent's opinion; the operator confirms in bulk |
| `opinion` "mixed" or "wrong" | Raises checking for that source at once |
| `opinion` "right, dedicated", or any row that lowers work | Waits for the operator's tick |
| `event` | Added to the working calendar as unconfirmed |
| `remark` (including "nothing found", with what was tried) | Stored and shown; closes nothing |

`task.next` answers in about 120 tokens:

```json
{"task":"T-41","kind":"find_sources","subject":"Karina","event":{"id":"E-0417","date":"2025-04-26","name":"spring festival day 2"},
 "know":{"sources":7,"pictures":41},"want":"publishers VoxVulgi does not have; fan accounts and galleries first",
 "answer_with":["source","link","remark"],"expires_s":1800}
```

**Errors (8):** `BAD_INPUT`, `UNKNOWN_ID`, `NOT_PERMITTED`, `TASK_EXPIRED`, `TOO_MANY`, `STORE_BUSY`, `NO_TASKS`, `APP_NOT_READY`. Each carries one sentence and the next move.

**Arithmetic (L4, my part).** Tool traffic per task is about 400 tokens (next 120, answer 200, reply 60). Adopting job 0007 gives 332 free event labels: at 20 per `place` task that is 17 tasks. Thirty sources need 30 `check_source` tasks at about 2,600 picture tokens each (eight 480 px thumbnails at about 324 tokens). Three agents at 50 writes a day leave about 150 receipt files a day.

</topic>

<topic id="narrow-permission" summary="Seat keys under L8 and the bridge changes they need">

## The narrow sourcing permission (L8)

- **Seat key.** The operator creates a named seat in Options ("agent-1"). VoxVulgi writes one seat file; the client reads the seat named by `VV_SEAT`. The key is not the bridge token.
- **Allow-list.** A seat key passes only the five commands, `operation.get` for its own operations, and the four read-only GET routes. Everything else answers `NOT_PERMITTED`: every underscore command, the nine existing dotted writes, `ui_audit`, `ui_action`, `navigate`, `snapshot`, `dump`.
- **Actor.** Taken from the seat. A request `actor_id` that differs is refused, so one agent cannot pose as two.
- **Limits.** Per seat: calls per minute, rows per day, two open tasks. A switch in Options turns a seat off.
- **No paths.** No agent command accepts a file or folder.

Bridge changes needed (with runtime and architecture):

1. Seat check in `bridge_command` before dispatch (one list, about 30 lines).
2. `navigate`, `snapshot` and `dump` require the full token on the normal profile.
3. The sourcing family is a bookkeeping class, not queue-bound, so it works in Safe Mode.
4. Origin check on every POST (runtime's).

Honest limit: the full token sits in a file the same Windows user can read. A seat key stops mistakes and injected instructions that go through the client. It does not stop a program that goes looking for the other file. A real wall needs operating-system separation, which is out of version one.

</topic>

<topic id="looking-and-client" summary="Decisions on picture batches and on the command-line client">

## Two decisions

**Do agents need to look at batches of pictures in version one? No.** `check_source` returns at most eight paths of thumbnails VoxVulgi already has; the agent opens them with its own file reader. Batch review goes to Facial (`review_montage`, `review_decide`) on the hand-off folder; CUI Studio's `contact_sheet.export` is a second existing renderer. Revisit only if tasks measurably need more than eight pictures. Depends on T1: a sourced picture must have a thumbnail.

**Is the small client needed in version one? Yes, in Milestone 2; not in Milestone 1.** Milestone 1 has no agent commands. In Milestone 2 the client is where the seat key is read, the operation id is made and reused on retry, and UTF-8 is forced (Korean text crashed earlier scripts). It is HTTP only, has five subcommands plus `doctor` and `manual`, and has no engine dependency. Exit codes 0, 2 (act on the error), 3 (VoxVulgi not running; stop, never start it).

</topic>

<topic id="manual-chapter" summary="Version one chapter and quick start">

## Manual chapter for version one

Four topics, each under about 1,500 characters, plus five command entries:

1. What Sourcebook is; the words (subject, event, source, picture, task, link, opinion, waiting).
2. Quick start.
3. What you may suggest, and what VoxVulgi does with it. VoxVulgi measures; you never close anything.
4. Errors with the next move; the never-list.

```text
 1. vv doctor                    # app found, seat valid
 2. vv manual sourcebook         # this chapter only
 3. vv sourcebook status         # counts and what is waiting
 4. vv sourcebook task next      # one question; note what "answer_with" allows
 5. Do the thinking with your own tools (search, reading pages, opening sample pictures).
 6. vv sourcebook task answer T --from-file rows.json
 7. Found something outside a task? vv sourcebook suggest --from-file rows.json
 8. Every row needs evidence_url. "Nothing found" is a remark listing what you tried.
 9. NO_TASKS: stop and report vv sourcebook status --for operator.
10. Never fetch pictures yourself, write fetch scripts, or move, rename or delete files.
11. Never call navigate, snapshot or ui_action on the running app.
12. Never read cookie, token or seat files.
```

</topic>

<topic id="example-session" summary="One judgement task">

## Example session

```text
$ vv sourcebook task next
{"task":"T-41","kind":"find_sources","subject":"Karina","event":{"id":"E-0417","date":"2025-04-26"},
 "know":{"sources":7,"pictures":41},"answer_with":["source","link","remark"],"expires_s":1800}
$ vv sourcebook lookup --kind source --event E-0417 --fields name,family,pictures
{"rows":[{"name":"@fansite_a","family":"fansite","pictures":22}, …],"more":null}
  (agent searches and reads pages with its own tools)
$ vv sourcebook task answer T-41 --from-file rows.json
{"taken":4,"source":{"new":2,"known":1},"link":{"new":1},"waiting_for_operator":0,"task":"done"}
$ vv sourcebook status
{"my_tasks":0,"suggestions_today":4,"measured":{"@newfansite":"listing ok, 63 pictures in window"},"waiting":[]}
```

VoxVulgi walked the new source itself. The 63 is its count, not the agent's.

</topic>

<topic id="later-and-open" summary="Not in version one, operator questions, unverified">

## Not in version one (my area)

VoxVulgi-made contact sheets and `face` mode; agent tags and notes on pictures (agent words live in suggestions); a second look by another agent; proposed site profiles with a self-test; yield ranking of query lists; an MCP adapter; a background or tray start; agent-started hand-off to Facial or CUI Studio; `wait`, `why`, `--dry-run` in the client.

## Questions for the operator

1. May agents work while VoxVulgi is open but minimised? You start it; agents cannot. Default: yes.
2. When an agent thinks a picture belongs to an event, show it there marked "agent's opinion", or hold it until you tick it? Default: show it, marked.

## Unverified

- Store-only commands while the window is minimised: follows from the code, not run.
- Token cost of Facial's montage and its tile size: not re-inspected.
- Whether seat files should sit in app data or a folder the operator picks: architecture and runtime to settle.

</topic>
