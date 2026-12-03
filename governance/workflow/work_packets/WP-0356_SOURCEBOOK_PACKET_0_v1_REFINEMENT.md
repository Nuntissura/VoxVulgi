---
file_id: wp-0356-sourcebook-packet-0-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0356">

# Scope

Packet 0 of Sourcebook, the plan in `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` (operator-approved 2026-12-03 with defaults plus decisions O2 and O3). It ships no product code. It turns the plan into spec text, mock-ups and measured facts so that WP-0357 onward can be written as contracts.

In scope:

- Spec sections in `PRODUCT_SPEC.md` and `TECHNICAL_DESIGN.md` (MT-01).
- Static HTML mock-ups of Gallery, Viewer, Calendar, Subject and New (MT-02).
- Asset discovery through the create-assets skill (MT-03).
- Spikes 1, 2, 3, 4, 6, 7 and 12 from the plan's readiness checklist (MT-04 to MT-06).
- The normal or thin packet order chosen from spike 1, and BACKLOG board rows for WP-0357 to WP-0371 (MT-07).

Non-goals: any product code on the main branch; any write to the operator's live profile; spikes 5 and 8 to 11 (they ride with their packets); version or changelog changes; GPU work.

Invariants:

- The live profile is read only through read-only bridge commands.
- Spike code lives only in the throwaway worktree `VoxVulgi_wt_spikes` (branch `spike/wp-0356`), never merged.
- File and folder names Sourcebook will create carry only scrape ids (decision `D-2026-12-03-names-scrape-id`).

</topic>

<topic id="research" wp="WP-0356">

# Research basis

The research for the whole feature is in `governance/research/sourcing_manager_planning_20261203/`:

- `context/01` to `07`: digests of the old scrape initializer, the lived job 0007, the older jobs' 212 scripts, VoxVulgi backend, frontend and governance history, and Facial.
- `round_1` to `round_3`: seven specialist reports per round (UI, workflow, data model, acquisition, runtime, agent tooling, architecture), a synthesis and three critiques per round.
- `SOURCEBOOK_PLAN.md`: the settled plan; its "Research basis" topic lists the field sources taken and rejected (Immich, PhotoPrism, Hydrus, Stash, Lightroom, Eagle, Archive-It, Browsertrix, W3C PROV, SurrealDB docs, Cargo workspaces, MCP specification, and others), with URLs in the round files.

For this packet specifically:

- Spike pass values come from the plan's spike table; each spike records the measured value beside the pass value.
- The mock-up format (static HTML in `governance/mockups/WP-0356/`, inspected in a hidden browser) was chosen because the plan's screens must be judged visually before any contract, and static files need no build.
- UNVERIFIED until run: every number in the plan (paces, limits, tile speed, save waits, counts at 3 million rows, library picture count).

</topic>

<topic id="red-team" wp="WP-0356">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| A spike writes to the live profile | A spike command mutates the operator's library or subscriptions while measuring | MT-04 uses read-only bridge commands only; the evidence lists every call; any mutating command is refused before sending |
| Spike code leaks into the product | A worktree change is merged or copied to main | Worktree and branch named "spike"; never merged; MT-06 evidence records the main checkout's clean status after the run |
| Heavy CPU while the operator uses the PC | Builds for spike 6 run during a game | Spike 6 runs only when the operator says the PC is free; status says so |
| Mock-ups promise states the app cannot reach | A sketch shows green events for a subject with no reachable source | Mock-ups use only states listed as reachable in the plan; spike 2 decides whether sketches show the subscriptions or "subscribe first" |
| Spec text drifts from the plan | Spec rules contradict the plan after later edits | Spec rules cite plan decisions by ID; the plan topic "decisions" is the source |
| Names reveal the subject | A spec or mock-up uses person or event in a folder or file name | Decision D-2026-12-03-names-scrape-id is a spec rule; mock-ups show scrape ids only |
| Version drift | A spike build writes a version | Builds in the worktree only; main version 0.2.1 and BUILD_CHANGELOG.md checked byte-identical at the end |

</topic>

<topic id="open-decisions" wp="WP-0356">

# Open before the packet closes

- Normal or thin order: spike 1.
- Whether the first subject's sketches show subscriptions or "subscribe first": spike 2.
- Tile cache in packet 1 or packet 4: spike 4.
- Tag links in the existing tables or an `sb_` table: spike 7.
- Hard link plus local import, or a bulk register function, or copy: spike 12.
- Whether the engine can consume a workspace crate without lockfile drift: spike 6.

</topic>
