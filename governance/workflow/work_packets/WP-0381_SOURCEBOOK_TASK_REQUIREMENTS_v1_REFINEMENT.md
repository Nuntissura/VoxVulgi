---
file_id: wp-0381-sourcebook-task-requirements-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0381
---

<topic id="scope">

# Sourcebook | Requirements, buckets and agent handoff

Attach requirements, credits, bucket actions and resumable agent instructions to the task from WP-0380. Preserve legacy access, task-independent evidence and operator corrections. No new scheduler or sorter.

Step 3 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-020, VV-SB-POLICY-027, VV-SB-TD-011, VV-SB-TD-016, VV-SB-POLICY-005..007, VV-SB-POLICY-015, VV-SB-POLICY-021, VV-SB-TD-012. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

WP-0378 uses Sorter Core and opaque homes. BucketBar.tsx already distinguishes count from credited. sourcebook_jobs.rs removes the internal baseline from its public answer and resolves bucket state. Keep the existing guarded writes and expose missing buckets. [GitHub Projects](https://docs.github.com/en/issues/planning-and-tracking-with-projects/customizing-views-in-your-project/managing-your-views) shows several filtered views over one data set. Keep one task identity across views and seats.

</topic>

<topic id="red-team">

Copying a target can accidentally reuse prior images or apply a correction to another job. Compare distinct credited hashes with independent records before and after revision, reassignment, undo, replay and restart.

</topic>

<topic id="delivery">

MT-01. Bind requirements and buckets to the selected task. Show the criterion, target, credit, history and missing links. Prove additional targets exclude previous credits and use the existing filing control.

MT-02. Resume by task ID in the app and through vv. Return known work, source links, gaps and next actions. Preserve verified seat claims, expiry, explicit denials and stale-answer protection.

MT-03. Prove two tasks on one subject and two agents. Verify distinct credits, correction and undo, stale revisions, replay, restart, unchanged media homes on association and agent help.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0381/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
