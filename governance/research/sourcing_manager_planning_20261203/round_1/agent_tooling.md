---
file_id: sourcing-manager-planning-20261203-round-1-agent-tooling
file_kind: research_report
updated_at: 2026-12-03
role: agent-tooling designer
round: 1
---

<topic id="recommendations" summary="Eight recommendations with why, reuse, risk, proof">

# Agent tooling, round 1

Working command prefix is `src.` until R15 picks the name.

| # | What | Why | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| A | 16 commands replace the 400+ scripts | Each script family was one tool with new constants | Job queue, crawler variant logic, archivers, `operation.get`, `jobs.cancel` | New site fits no adapter → site rules as data, generic extractor | Replay 10 past events; scripts written = 0 |
| B | VV hands out one unit of work and computes closing from recorded rows | Free choice gave about 4 stills per event of 100–300, 7 of 21 accounts, 11 of 50+ videos | Claim-nonce pattern of the job store | Too rigid → agents add leads and may ask for an event | Closing refused when a required recipe was skipped |
| C | Dotted bridge commands as truth, a small `vv` command-line client as the agent's hands, MCP optional later | Dotted commands already have receipts and idempotency; a CLI works for any model with a shell | `surreal_desktop_bridge_manual.rs`, sidecar discovery | Poll storms → server-given wait, one connection per call | Socket count flat over a 1-hour run |
| D | Evidence is a by-product, never a statement | 41 one-off receipt/status scripts; coverage grid stayed `not_started` | `ingest_provenance`, lineage pattern | Store chatter → one batched write per command | No command accepts an agent-typed count or status |
| E | One contact-sheet renderer, three fixed grids | 14 sheet implementations | ffmpeg thumbnail code | Tiles too small → face mode, 218 px minimum | Tokens per reviewed image measured |
| F | Agent verdicts are suggestions; no file moves | 544 operator rejects, 1,495-row re-audit | Facial review queue | Pile-up → backlog hold | A suggestion cannot change the kept count |
| G | A 9-topic manual chapter replaces the 255 KB spec | 44 KB of rules before any work | `agentManual.json` | Drift → existing "every served command is described" test | No-context agent finishes one event from the quick start |
| H | Site rules, recipes, dead ends are data VV enforces | 26 gallery, 19 press, 15 Naver scripts differed only in lists and regex | Crawler best-variant logic | Bad proposed rule → `proposed` state, self-test | Rule table replays the census cases |

</topic>

<topic id="primitive-set" summary="The 16 commands, side effects, replaced scripts">

## The primitive set (R12)

N = network, always a queued job under per-host budgets. L = local.

| Command | Purpose | Key parameters | VV records by itself | Replaces | Net |
|---|---|---|---|---|---|
| `src.next` | One assignment plus lease | subject?, kind?, event? | unit, actor, lease | hand-picking, `start_here`, lock files | L |
| `src.close` | Close or `--release` a unit | unit, note? | computed state, evidence links | "exhausted" prose, 44 paperwork scripts | L |
| `src.status` | Counts, my units, holds, backlog | scope, fields, limit | nothing (derived) | `quota_report`, state writers, `*_latest.json` | L |
| `src.registry.upsert` | Batch add/change subjects, events, accounts, site rules, recipes | kind, rows or file | who, when, old value | event-index appenders, roster JSON, inline aliases | L |
| `src.registry.list` | Read registry rows | kind, filter, fields, cursor | — | ledger scans | L |
| `src.lead.add` | Hand in found URLs, handles, containers | rows, unit | origin unit, new versus known | 7 seed builders, merge, candidate filters | L |
| `src.find.search` | Run query recipes on an engine | unit, recipes, engine, pages | each query, pages, hits, net-new, status per request | 21 search harvesters, 33 YouTube discovery drivers, Reddit collectors | N |
| `src.find.enumerate` | Walk an account, site index, id range or page | unit, account / site rule / url, window | posts seen, media found, complete yes/no, blocks | 53 gallery fetchers, 25 DCInside and 16 Naver-blog crawlers, account enumerators, suffix probes | N |
| `src.capture.fetch` | Leads → originals on disk | unit or lead selection | rewrite rule used, size, truncation check, sha256, perceptual hash, gate result, duplicate link, neutral name, source, event | importers, `source_probe`, six batch-prep scripts | N |
| `src.capture.frames` | Video → culled frames | unit, video lead or library item, interval, cap | parent video, timestamp, sampled/kept, sharpness | video download, extract, 21 batch runners, cull scripts | N/L |
| `src.review.sheet` | Contact sheet of a selection | selection, mode, grid, page | sheet id, tile→capture map, viewer | 14 sheet builders | L |
| `src.review.suggest` | Keep, drop, unsure by tile | sheet, tiles, reason code | actor, verdict as suggestion | 41 one-off markers, 5 decision tools, 19 reject scripts | L |
| `src.handoff` | Send to Facial / pull decisions | selection, direction | manifest hash, session id, decisions | `facial_project_cli.ps1` | L |
| `src.annotate` | Tags and notes | selection, tags, note | actor | — (R9, R10) | L |
| `src.reconcile` | Files versus records | scope, dry-run | differences, repairs | 7 ledger-repair scripts | L |
| `src.adopt` | Take over an old job folder (R21) | folder, old ledger | file→capture map by sha256 | migration scripts | L |

Run control reuses `operation.get`, `jobs.inspect`, `jobs.cancel`.

Pruned from the 23 + 20 proposals: query planning, page fetch, media extraction, original-URL resolve, probe, download, gate, dedupe, clustering and import are stages inside the four network commands. Coverage and source-registry writes have no command: they are side effects. Leases live in `next`/`close`. Launchers vanish because every network command is a job. Identity scoring stays in Facial (R2, R19).

</topic>

<topic id="next-step-api" summary="VV decides the next step; closing needs recorded evidence">

## VV decides the next step

`vv src next` (optional `--subject`, `--kind dig|review|timeline|roster`, `--event`) answers in about 150 tokens:

```json
{"unit":"U-3F2","kind":"dig","event":{"id":"E-0417","date":"2025-04-26","label":"spring festival day 2"},
 "family":"video_fancam","lease_s":900,
 "do":["find search --unit U-3F2 --recipe all","capture frames --unit U-3F2"],
 "done_when":{"recipes":"0/6 run","sample":">=12 frames per video before drop","stop":"net-new <5% of last 200"},
 "have":{"captures":41,"median_event":180},"budget":{"requests":400}}
```

`vv src close U-3F2` takes no outcome. VV computes `done`, `dry`, `saturated`, `blocked` or `partial`, or refuses:

```json
{"error":"EVIDENCE_MISSING","missing":["recipe R4, R6 not run","3 of 9 videos dropped with <12 frames sampled"],
 "next":"find search --unit U-3F2 --recipe R4,R6"}
```

Free choice keeps discovery creative but produced hand-picked subsets and one-keyword "exhaustion". Pure assignment loses finds outside the plan. The hybrid: VV orders units (timeline, then roster, then event × source family, weakest events first); agents hand in any lead, account or event they find, and those become new units with their own `done_when`.

Lease: 15 minutes, renewed by any command naming the unit; a running job holds it. Expired units return to the queue with recorded progress (Temporal heartbeat and SQS visibility-timeout patterns; beads' atomic claim has no expiry, the gap to avoid).

Hardening: VV sometimes issues an audit unit for a closed unit to another actor with other recipes; enough net-new reopens it and lowers that recipe set's rank.

</topic>

<topic id="transport" summary="Bridge dotted family, CLI client, MCP optional later">

## Transport

Primary: new dotted `src.*` commands on the bridge, called through a small `vv` executable.

- Bridge: dotted commands persist a receipt before and after, return it for a repeated operation id, and answer 409 for the same id with other input (`surreal_desktop_bridge_manual.rs:374-431`), the same contract as Stripe's idempotency keys. Needed: a write class not tied to queue workers (bookkeeping must work in Safe Mode), and receipts as database rows, since one file per operation will not scale (cross-role dependency).
- CLI (own small crate, HTTP only): PID-checked discovery with a ≤3 s health timeout; token never printed; actor from `VV_ACTOR`; operation id generated and reused on retry; UTF-8 forced; bodies over 128 KiB sent as `--from-file`; output capped at 4,000 characters with a cursor; exit codes 0 / 2 (actionable) / 3 (app unreachable). `vv src wait` sleeps on the server's `poll_after_s` (≥5 s). No long-poll: the bridge has 5 s socket timeouts and a thread per connection.
- MCP: not primary. Definitions are re-sent every request (OpenRouter: 8.5k–19k tokens for 46 tools; the same task cost 1,421 input tokens by CLI, 59,417 by default MCP). Scale Labs found frontier models equal on both and warns against offering both. A stdio adapter can be generated later from the same command table; its one real gain is inline sheet images. MCP Tasks are still experimental.

Resolved: agents must use the operator's normal running app. An `--agent-headless` copy has its own data folder the operator never sees. UNVERIFIED: whether the normal profile can start hidden; if not, that is a prerequisite for R13.

</topic>

<topic id="visible-results" summary="What a run leaves behind for the operator">

## Headless but visible (R13)

Left behind without anyone writing it:

- Run record: actor, units, times, captures added, closing state per unit.
- Results inbox: captures new since the operator last looked, by event, with the agent's suggestion and reason.
- Contact sheets: every sheet an agent viewed, same tile labels.
- Counts: event × source family grid with typed state and found / net-new / kept.
- Holds: what is stopped, why, what clears it.
- Activity list: who did what, by operation id.

`vv src status --for operator` gives the same facts as five plain lines. Layout belongs to the frontend role.

</topic>

<topic id="agent-review-and-facial" summary="Contact sheet spec, suggestions, Facial hand-off">

## Review by agents

Sheet (one renderer, CPU only): 1092 × 1092 px, the largest square the standard Claude vision tier takes without shrinking (28 px patches, 1,568-token limit; about 1,520 tokens per sheet). Grids: `overview` 5×5 (25 tiles of 218 px, about 61 tokens per image), `default` 4×4 (273 px), `detail` 2×2. Mode `face` crops the largest face. Maximum 25 tiles: Anthropic reports errors under 200 px, and the old 8×5 sheets (320×180 thumbs) fell below that once downscaled. An optional `large` sheet (1932 px, up to 49 tiles) suits models with the high-resolution tier. A single 480 px thumbnail costs about 324 tokens, so sheets are three to five times cheaper per image and need far fewer calls. Tiles carry burned-in labels (A1…E5); a sidecar maps label → capture; near-duplicates sit side by side. UNVERIFIED: image token rules of non-Claude models.

Verdicts: stored as `agent_suggested` with actor and sheet. Fixed reasons: `wrong_person`, `not_a_photo`, `derivative`, `low_quality`, `video_cover`, `other`. Only the operator, or a Facial decision marked operator-confirmed, is final. Lanes are states, not folders.

Facial: `src.handoff --to facial` exports at most 20,000 images per folder (Facial's dedupe cap), writes a neutral sha256 manifest outside the image folders, drops `identity_gate_dir`, `identity_dedup` and `review_init` files into `<workspace>/.facial/data/api/commands/`, stores the session id, and reads decisions back by sha256. VV never opens Facial's database and never renames after hand-off. UNVERIFIED: whether `FACIAL_WORKSPACE_ROOT` leaves a running Facial window untouched.

</topic>

<topic id="manual-chapter" summary="Chapter outline and 20-line quick start">

## The manual (R14)

Nine topics under about 1,500 characters each, plus 16 command entries. `vv manual src` prints only this chapter.

1. What this is; the eight words (subject, event, source family, unit, lead, capture, suggestion, hold).
2. Quick start.
3. The loop: `next` → find → capture → sheet → suggest → `close`.
4. What "done" means per source family; why closing can be refused.
5. Finding: recipes, accounts, site rules; proposing a rule.
6. Capturing: stills, frames, what VV names and stores.
7. Looking: sheets, reasons, what an agent may decide.
8. Errors and holds with the next move.
9. Other agents; the never-list.

```text
 1. vv doctor                      # app found, version, actions on, queue running
 2. set VV_ACTOR=<model>.<agent-n> # required; every action carries it
 3. vv manual src                  # this chapter only
 4. vv src status                  # counts, holds, review backlog
 5. vv src next                    # one unit: event, source family, done_when
 6. Run the commands listed in "do". Add --unit to every command.
 7. vv src find search --unit U --recipe all
 8. vv src find enumerate --unit U --account all
 9. vv src wait --unit U           # sleeps as long as VV says; never loop yourself
10. Found another account, page or event? vv src lead add / registry upsert.
11. vv src capture fetch --unit U  # VV resolves originals, dedupes, names, stores
12. vv src review sheet --unit U   # open the image path it returns
13. vv src review suggest --sheet H --drop B3,C1 --reason wrong_person --keep rest
14. vv src close U                 # VV decides the state or lists what is missing
15. EVIDENCE_MISSING: run the "next" command it gives, then close again.
16. HOST_COOLDOWN or HOST_BLOCKED: do not retry; take the next unit.
17. NO_WORK: stop and report vv src status --for operator.
18. Never write a fetch script. If a site fits no rule, propose one (topic 5).
19. Never move, rename or delete files; never read cookie or token files.
20. Unsure about a command? vv src <command> --help (one screen).
```

</topic>

<topic id="parallel-agents" summary="Observable, attributable, recoverable, parallel-safe">

## Parallel agents

- Observable: every command writes rows the app shows; `status --actor` lists one agent's work.
- Attributable: actor and operation id on every written row.
- Recoverable: a repeated operation id returns the stored receipt; expired leases re-queue with progress; `reconcile` repairs files versus records.
- Parallel-safe: exclusivity is one unit, never a lane. Host budgets are global, so three agents cannot triple load. Storage is content-addressed, so a double download is harmless. Counts are derived.

</topic>

<topic id="errors-and-holds" summary="Fixed error codes and hold reasons with next move">

## Errors an agent can act on

Shape: `{"error":CODE,"msg":one sentence,"next":command?,"retry_after_s":n?}`.

| Code | Next move |
|---|---|
| `BAD_INPUT` | Fix the named field; a valid example is shown |
| `UNKNOWN_ID` | `registry list` or `status` |
| `LEASE_EXPIRED` | `next` again |
| `LEASE_HELD` | Take another unit |
| `OP_CONFLICT` | New operation (the CLI does it) |
| `EVIDENCE_MISSING` | Run the given `next`, close again |
| `HOST_COOLDOWN` | Work elsewhere until `retry_after_s` |
| `HOST_BLOCKED` | Unit goes on hold; take another |
| `HOST_DEAD` | Do not fetch; propose a recheck only if evidence is old |
| `BUDGET_SPENT` | Close; VV marks `partial` |
| `BACKLOG_FULL` | `next --kind review` |
| `STORE_BUSY` | Same command after `retry_after_s` |
| `NO_WORK` | Stop and report |
| `APP_NOT_READY` | Stop; tell the operator |

Hold reasons shown to the operator: `cooldown`, `needs_sign_in`, `needs_operator_decision`, `host_dead`, `budget_spent`, `review_backlog`, `disk_low`, `queue_paused`.

</topic>

<topic id="site-knowledge-as-data" summary="Rules and recipes as enforceable data">

## Site knowledge and recipes as data

- `site_rule`: host pattern, kind (gallery, article, sitemap, MediaWiki, WordPress, sequential probe, generic), extraction pattern, ordered original-URL rewrites, fixed header profile, minimum delay, maximum parallel requests, sign-in need, state (`ok`, `blocked`, `dead`, `saturated`) with evidence and `recheck_after`.
- `query_recipe`: template with slots (`{alias}`, `{event}`, `{date}`, `{venue}`, `{language}`, `{site}`), engine, and the source families where it is required for closing.
- `source_family`: closed list (579 free strings today).

VV enforces: agents may slow a host, never speed it past the rule; dead hosts answer `HOST_DEAD`; required recipes gate `close`. Seed data comes from the census: 13 URL rules, 9 discovery shapes, 12 dead ends. An agent-added rule is `proposed`, must pass a self-test, and is promoted after repeated success or by the operator. Recipes are ranked by net-new per request. One fixed honest header profile per host; no rotation to get past a refusal.

</topic>

<topic id="example-session" summary="One agent digging one event">

## Example session

```text
$ vv src next
{"unit":"U-3F2","kind":"dig","event":{"id":"E-0417","date":"2025-04-26"},"family":"fan_account_posts",
 "do":["find enumerate --unit U-3F2 --account all"],"done_when":{"accounts":"0/21 in window ±2d","discovery_pass":"0/1"}}
$ vv src find enumerate --unit U-3F2 --account all
{"op":"O-91","state":"running","poll_after_s":20}
$ vv src wait --unit U-3F2
{"accounts":"19/21","posts":212,"media":640,"net_new":418,
 "holds":[{"account":"A-07","reason":"needs_sign_in"},{"account":"A-15","reason":"cooldown","retry_after_s":3600}]}
$ vv src lead add --unit U-3F2 --account "@newfansite" --note "credited in 14 reposts"
{"added":1,"known":0,"becomes":"U-3F9"}
$ vv src capture fetch --unit U-3F2
{"op":"O-92","state":"running","poll_after_s":30}
$ vv src wait --unit U-3F2
{"fetched":418,"stored":371,"exact_dupes":39,"truncated_retry":8}
$ vv src review sheet --unit U-3F2 --grid overview --page 1
{"sheet":"H-88","path":"…/sheets/H-88.jpg","tiles":25,"pages":15}
$ vv src review suggest --sheet H-88 --drop B3,C1 --reason wrong_person --keep rest
{"suggested":{"keep":23,"drop":2},"final":0}
$ vv src close U-3F2
{"error":"EVIDENCE_MISSING","missing":["discovery pass not run"],"next":"find search --unit U-3F2 --recipe new_accounts"}
$ vv src find search --unit U-3F2 --recipe new_accounts
{"queries":4,"hits":57,"new_accounts":2}
$ vv src close U-3F2
{"state":"partial","why":"2 accounts on hold","reopens_when":"holds clear","event_total":412}
```

</topic>

<topic id="gaps-qol-failures" summary="Gaps, quality-of-life wins, failure scenarios">

## Gaps, wins, failure scenarios

Gaps in the operator's ideas:

- "Dig every site" has no end unless "done" is defined per source family; that definition is the real fix for R5.
- The timeline cannot be finished first: 277 of 456 events were found by digging. Timeline and digging must feed each other.
- The best source in job 0007 was X; VV's sign-in window covers only YouTube, Instagram, TikTok.
- R7 makes folders unreadable to agents too; they need `status` and sheets, never folder listings.

Wins: `vv doctor`; `--dry-run` showing queries and request count; `--for operator` summaries; recipe yield ranking; audit units; `vv src why <capture>` for the provenance chain.

| Failure | Mitigation |
|---|---|
| Agent writes scripts again | Only VV names and stores captures; eval counts scripts |
| Agent games closing with junk queries | Recipes are VV-rendered; free queries add leads but do not count |
| Unit too large for one context | Unit = one event × one source family; progress survives the lease |
| Receipt and row volume | One operation per batch; receipts as rows |
| Poll storms | `poll_after_s` floor enforced by the CLI |
| Stale site rule | Rule state plus `recheck_after`; status recorded per request |
| Suggestions read as truth downstream | Manifest carries state and origin; only confirmed counts |

</topic>

<topic id="names" summary="Five candidate names">

## Candidate names (R15)

1. **Sourcebook** (recommended): one book per subject holding calendar, sources and captures; fits a person or a brand.
2. Fieldwork
3. Trove
4. Scout
5. Dossier

</topic>

<topic id="resolved-and-operator-questions" summary="Technical answers and operator questions">

## Resolved technical questions

- CLI or MCP first: CLI over the bridge. Dotted or underscore: dotted. Long-poll: no.
- Who decides "exhausted": VV, from recorded rows.
- Raw fetch for agents: no; generic page mode plus proposed site rules.
- Identity models in VV: no; Facial.

## Questions for the operator

1. May VV use your own signed-in X (Twitter) account to read fan accounts, slowly, as it does for YouTube, Instagram and TikTok? Default: yes.
2. Should an agent's keep/drop suggestions ever become final without you looking? Default: never.
3. How many agents may work at once? Default: three.
4. When a run ends, is a line in the app enough, or also a pop-up? Default: app only.

</topic>

<topic id="sources" summary="What was read and what was rejected">

## Sources

- Anthropic, Writing effective tools for agents: https://www.anthropic.com/engineering/writing-tools-for-agents
- Anthropic, Agent Skills: https://www.anthropic.com/engineering/equipping-agents-for-the-real-world-with-agent-skills
- Anthropic, Vision limits: https://platform.claude.com/docs/en/build-with-claude/vision
- MCP specification: https://modelcontextprotocol.io/specification/2025-06-18/server/tools , https://modelcontextprotocol.io/specification/2025-06-18/basic/transports , https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/tasks
- OpenRouter, MCP vs CLI vs Skills (one task, vendor measurement): https://openrouter.ai/blog/insights/mcp-vs-cli-vs-skills
- Scale Labs, MCP vs CLI: https://labs.scale.com/blog/mcp-vs-cli
- Stripe, Idempotent requests: https://docs.stripe.com/api/idempotent_requests
- Temporal, activity heartbeats: https://docs.temporal.io/encyclopedia/detecting-activity-failures
- AWS SQS visibility timeout: https://docs.aws.amazon.com/AWSSimpleQueueService/latest/SQSDeveloperGuide/sqs-visibility-timeout.html
- beads README: https://raw.githubusercontent.com/steveyegge/beads/main/README.md
- VV source, read-only: `surreal_desktop_bridge.rs`, `surreal_desktop_bridge_manual.rs`.

UNVERIFIED: Anthropic "Code execution with MCP" figures (search snippets only); Task Master `next` (unofficial mirrors only); server-side single-chapter manual (the CLI filters client-side).

Rejected: MCP as primary (definition cost, per-harness setup); hand-written curl (token handling, encoding crashes, no retry identity); long-poll (socket timeouts, past TIME_WAIT incident); one command per site (script sprawl again); agent-declared status or counts; file locks (three stale-lock incidents); a "run my script" command (evidence leaves VV); deferred tool loading (needless at 16 commands).

</topic>
