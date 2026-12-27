---
file_id: wp-0379-sourcebook-tasks-landing-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: in_progress
wp: WP-0379
---

<topic id="scope">

# Sourcebook | Tasks landing and navigation

The parallel Rust kit track starts here and continues through WP-0386 under VV-SB-POLICY-022, VV-SB-POLICY-027 and VV-SB-TD-013. Verify Portal ownership first. Reuse shared capability through its owner and keep the first host-only navigation change independent. Preserve actual records and all other modules’ files and database rows.

Open Tasks first and put the existing single-subject list within reach. Keep the shared Calendar separate. Use the existing host UI and subject reads until named tasks arrive. No schema migration or new shared implementation. Host navigation can proceed alongside independent Portal work.

Step 1 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-012..014, VV-SB-POLICY-017..020, VV-SB-TD-009..011. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

The inspected governance/snapshots/calendar_review/initial_1798381078838.png shows seven Today posts before the older appearances. SubjectPage.tsx hides SubjectDig behind Sources and leads, where the same picker mixes timeline, events and sources. Reuse its paged calendar.resolve and dig.report data in Tasks instead of creating another event store. [Google Calendar](https://support.google.com/calendar/answer/6110849?hl=en) separates Schedule and Month. [WAI tabs](https://www.w3.org/WAI/ARIA/apg/patterns/tabs/) describe a visible selection and keyboard focus. [React](https://react.dev/learn/preserving-and-resetting-state) documents key-based state reset. Test a rapid subject switch and active panel focus.

</topic>

<topic id="red-team">

Reusing a cursor across people leaks unrelated results. Scope each request to the selection, drop late results and test empty, error, retry and subsequent pages. Check hidden import routes and viewer jumps after reordering.

</topic>

<topic id="delivery">

MT-01. Open Tasks by default. Show Calendar, Gallery, Subjects and Sources in order, keep Import secondary and preserve direct routes, viewer links, stable agent actions, keyboard access and tab help.

MT-02. Select a legacy subject and read its requirements and chronological list. Reach event research and the same Calendar event, plus sources and undated leads. Preserve group-only uncertainty, missing-media dates and paging. No fabricated jobs, writes on selection or duplicate research panel.

MT-03. Prove the navigation round trip. Exercise no subject, two subjects, quick switching, a second page, one event with no pictures, Import and direct Calendar entry. Check manual and model instructions, compact and wide layouts without new cards.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0379/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
