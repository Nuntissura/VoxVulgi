---
file_id: sourcing-manager-planning-team-brief
file_kind: research_brief
updated_at: 2026-12-03
---

<topic id="what-this-is" status="active">

# Team brief: VoxVulgi as manager and bookkeeper of sourcing work

This is planning and research only. Nobody builds, runs, launches or edits product code. The output is a detailed plan the operator reads when they return, plus a short list of questions only the operator can answer.

The operator is non-technical and visual-first. They lose focus on long technical text. Write plainly. Resolve technical questions inside the team; never push a technical choice to the operator.

</topic>

<topic id="operator-request" status="active">

## What the operator asked for (every item is in scope)

- R1. VoxVulgi (VV) becomes the manager and bookkeeper of image-scrape work and provides the tools agents use. Today a Python initializer generates a governed folder per scrape job and agents improvise the rest.
- R2. Sorting stays in the sibling app Facial (`D:\Projects\LLM projects\facial`). The operator does not want a third sorting app. A lighter sorter also exists in CUI Studio (`D:\Projects\LLM projects\cui-studio`).
- R3. A better, mechanical system that tracks sources.
- R4. Strategy: build a calendar/timeline first. Place every publicly known event, show, appearance, photoshoot and undisclosed item on it (example: Karina of Aespa, from pre-debut until now). Then dig every website, social platform, hub and fan community against that timeline.
- R5. Fix the main failure: agents only did surface look-ups and dug deep only after hard pushing.
- R6. Enrich image libraries by grabbing frames from YouTube videos; this should work together with VV's existing YouTube, TikTok and Instagram modules.
- R7. File and folder names must not link an image to the scrape job, artist or source. VV tracks that link itself and does the renaming. File metadata is low priority; file name and folder name are enough for now.
- R8. New: a calendar for announced future appearances (event name, location, time) so work can be planned ahead or caught up.
- R9. New: a robust tag system, to be extended later to the video, Instagram and TikTok archivers.
- R10. New: a notes system, so the operator can write notes under images.
- R11. Evaluate and challenge the operator's ideas. Find gaps, improvements and quality-of-life wins.
- R12. Find the tools agents kept building themselves over and over, and replace them with single primitives where only values or links change.
- R13. Agents use VV headless for all of this, but the operator still wants to see the results.
- R14. VV's built-in manual must explain the feature.
- R15. Name the feature. It is K-pop idols today, adult performers tomorrow, a fashion house or design studio next year. The name must fit all of them.
- R16. Concerns to deliberate (not a limit): anti-bot and IP blocking; VV disk and port usage (VV has hammered ports and disks before); database backpressure; attestation; concurrency.
- R17. The media gallery is in dire need of a revamp/refactor.
- R18. Start breaking up the app: no more large crates. Everything built for this should be small crates, possibly several bundled together. Find the best practice.
- R19. Do not hammer the GPU.
- R20. Operator questions: at most 50, ideally about 20, non-technical, only what the team cannot settle itself.
- R21. Clarification given later: the calendar idea stays. All older scrape plans are abandoned. Scrape jobs are restarted, or existing jobs are restructured, to conform to the new method this team proposes. So the plan needs a migration path for existing job folders.
- R22. The operator pointed at the tools agents keep using or creating as the most useful evidence (older jobs 0004 to 0006, and the newest job 0007).

</topic>

<topic id="evidence-pack" status="active">

## Evidence pack (read what your role needs; do not re-inspect the source systems)

All in this folder (`governance/research/sourcing_manager_planning_20261203/context/`):

- `01_scrape_initializer_digest.md`: how the Python initializer and its 255 KB rule spec work; what is prose-only versus enforced.
- `02_scrape_task_lived_digest.md`: how the newest real job (0007) actually went; tools, data shapes, failures.
- `03_vv_backend_digest.md`: VV engine, database, job queue, archivers, agent bridge, crate sizes.
- `04_vv_frontend_digest.md`: VV frontend, media library, UI rules, agent-operable UI contract, manual.
- `05_vv_governance_history_digest.md`: VV work-packet conventions and lessons from past failures (ports, disk, NAS, polling, providers).
- `06_facial_digest.md`: what Facial does, its agent surface, its on-disk footprint, overlap with this feature.
- `07_older_jobs_tool_census.md`: census of 212 hand-written scripts across three older jobs and a proposed primitive set.

Facts already established that every role must respect:

- VV is a Tauri 2 desktop app: Rust engine (about 124k lines, one crate), Tauri shell (about 19k lines), React 19 frontend (about 51k lines, one 6,365-line page component serving five pages). Database is an owned SurrealDB server. Three separate crates, no Cargo workspace.
- VV already has: an image crawler with provenance tables, a job queue with per-track budgets, a headless agent bridge with token-authenticated commands, an in-app sign-in window for YouTube/Instagram/TikTok, a built-in manual (`agentManual.json`).
- VV does not have: subjects, events, calendar, notes, a working tag system (tables exist, nothing writes them), perceptual hashing, multi-frame extraction, a per-host rate limiter, a real gallery (no lightbox, tiny thumbnails).
- Facial already has: identity gate, dedupe, quality bands, keep/review/cull, tags, notes, a Timeline tab that reads an Obsidian event store. Facial keys notes and tags by file path and has no re-key on rename; review and match use sha256.
- The newest job folder is about 2.4 million files and 572 GB. Scale matters.
- VV UI rules: no new cards; list-first is currently mandated by the product spec; every control must be declared for the agent bridge; verification is headless.
- Past VV failures to design against: a new connection per ping (15,825 sockets in TIME_WAIT), re-hashing a large file on every poll, NAS probes with too-short timeouts, per-surface polling loops, filesystem or network work inside database write locks, provider bursts causing blocks.
- Next free work-packet number in VV is WP-0356.

</topic>

<topic id="boundaries" status="active">

## Boundaries for every role

- Scope is collecting, organizing and tracking media with provenance: subjects, calendar, sources, captures, tags, notes, gallery, agent tools. Downstream use of the images is not part of this feature and is not designed here; the handoff to Facial is a neutral list of files and facts.
- Every item gets a date where one is known, and each subject can carry a birth date, so the age of the subject at capture is derivable. Filters and handoffs must be able to include or exclude by date range and by age at capture. Treat this as a normal data-model requirement.
- Blocking and rate limits: design to stay under limits and to stop cleanly. In scope: per-host and per-account budgets, pacing, backoff, circuit breakers, visible hold reasons, the operator's own signed-in sessions through VV's existing sign-in window, official feeds and APIs. Out of scope: CAPTCHA solving, browser fingerprint spoofing, proxy or IP rotation, throwaway account farms.
- Credentials: never read or quote cookie or token files.
- No GPU work anywhere in the proposal unless it is optional and off by default. Prefer CPU-cheap methods.
- Read-only. Write only your own report file. No builds, no app launch, no scripts from the scrape jobs.
- Do not invent VV facts. If the evidence pack does not say it, mark it UNVERIFIED.
- Research the field before proposing. Use web search and read primary sources (project docs, source code, issue trackers). Name what you checked and what you rejected.

</topic>

<topic id="report-format" status="active">

## Report format for every role

- Write your report to the path given in your task. Start with YAML frontmatter (`file_id`, `file_kind: research_report`, `updated_at: 2026-12-03`). Wrap each section in a flat `<topic id="kebab-case-id">` tag, blank line after the opening tag and before the closing tag.
- Lead with your recommendations, then the reasoning.
- For every recommendation give: what, why, what it reuses in VV or Facial, risk and mitigation, how it would be proven.
- List: gaps you found in the operator's ideas, quality-of-life wins, failure scenarios with mitigations, technical questions you resolved (with the answer), and questions only the operator can answer (plain language, each with a recommended default).
- Sources: list what you read on the web with URLs, and what you rejected and why.
- Return to the lead a summary of at most 250 words and the report path.

</topic>
