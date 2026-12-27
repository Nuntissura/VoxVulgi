---
file_id: wp-0380-sourcebook-task-identity-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0380
---

<topic id="scope">

# Sourcebook | Task manager and named task identity

Apply VV-SB-POLICY-022, VV-SB-POLICY-027 and VV-SB-TD-013. Keep the durable VV adapter in the host. Verify Portal ownership before extracting reusable task logic. Preserve current records and all other modules’ files and database rows.

Manage named tasks for a subject with stable IDs and explicit adoption of prior briefs. Keep the same shared events. Preserve the existing subject-based workflow and defer new task-specific requirement and filing actions to WP-0381.

Step 2 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-015, VV-SB-POLICY-018..020, VV-SB-TD-008..011. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

sourcebook_jobs.rs history and resume currently read by subject. Job::new in voxvulgi_toolbox/src/dig.rs derives a subject/event ID for the ledger, and task.next claims a branch. Neither identifies a named task. Reuse the versioned store and guarded operations from WP-0371. [SurrealDB indexes](https://surrealdb.com/docs/reference/query-language/statements/define/indexes) support uniqueness constraints. Enforce uniqueness on stable identity, never on a display label. Avoid migrating evidence or changing existing branch IDs.

</topic>

<topic id="red-team">

A duplicated display name can misdirect writes. Resolve identity by ID, fail ambiguous targets and verify two tasks share one event without sharing task state. Race two adoption requests. One binding survives replay, stale revisions and restart. Preserve unbound historical records and opaque paths.

</topic>

<topic id="delivery">

MT-01. Persist named tasks with stable identity. Create, select, rename and reopen using explicit subject bindings. Reject missing names and stale writes. Preserve Unicode, same-subject tasks and independent IDs through restart.

MT-02. Adopt an existing brief only on explicit selection. Keep the unadopted route usable, preserve history, source links, references and credits and reject duplicate adoption. Avoid automatic naming or generated targets.

MT-03. Verify the task manager against independent store reads. Prove create and replay, two tasks on one subject, a brand, rename without ID churn, ambiguous mutation refusal, adoption conflict and restart. Keep agent and operator instructions aligned.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0380/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
