---
file_id: wp-0383-sourcebook-task-timeline-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0383
---

<topic id="scope">

# Sourcebook | Individual task timeline

Integrate the single-task chronological list with named tasks and the Calendar Kit. Keep Tasks as the operator’s research view. Preserve access to sources and unresolved leads.

Step 5 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-020, VV-SB-POLICY-027, VV-SB-TD-011, VV-SB-TD-016, VV-SB-POLICY-013..015, VV-SB-POLICY-023, VV-SB-TD-014. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

Use [React effect cleanup](https://react.dev/reference/react/useEffect) to discard delayed replies across task changes. Follow the [APG disclosure pattern](https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/) for secondary actions. Use the verified Calendar Kit civil date types, group dates without inventing precision, retain IDs for return and verify same-date page ties.

SubjectDig.tsx separates TimelineRows and BranchReport. timeline.rs returns group_only, markets and next_action. [FullCalendar list](https://fullcalendar.io/docs/list-view) groups events by date. Reuse shared event references and add task context. Avoid copying events or treating an item count as research coverage.

</topic>

<topic id="red-team">

Same-day posts can bury appearances and a group listing can imply attendance. Keep entries distinct within a date and show uncertainty. Verify cursor boundaries with multiple rows on a single date and both task scopes.

</topic>

<topic id="delivery">

MT-01. Group the selected task chronologically. Separate dates from publication times, posts from appearances and uncertain group participation from verified individual involvement. Include unplaced leads, partial dates and events without media.

MT-02. Open evidence, media, research actions and the shared Calendar event from a date. Return to the same selection and scroll position. Expose continuation across pages without losing undated leads.

MT-03. Verify the same subject across two tasks, one shared event, a brand campaign, a group-only event, ties across pages, no events and delayed responses. Reconcile evidence links and source counts with the underlying records.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0383/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
