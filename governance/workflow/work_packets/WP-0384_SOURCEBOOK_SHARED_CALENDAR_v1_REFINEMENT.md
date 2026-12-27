---
file_id: wp-0384-sourcebook-shared-calendar-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0384
---

<topic id="scope">

# Sourcebook | Standalone month and year Calendar

Use Calendar Kit for standalone month and year navigation across the common history. Keep task research in Tasks. Retain the operator’s existing editing, attachment, import and event workflows.

Step 6 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-020, VV-SB-POLICY-027, VV-SB-TD-011, VV-SB-TD-016, VV-SB-POLICY-013..014, VV-SB-POLICY-024, VV-SB-TD-007, VV-SB-TD-014. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

YearStrip.tsx jumps to months from a paginated list. [Apple Calendar](https://support.apple.com/en-asia/guide/iphone/iphfd1054569/ios) supports compact and detailed month indicators. [Outlook](https://support.microsoft.com/en-us/outlook/how-do-i-switch-to-month-view) distinguishes month navigation from agenda reading. [WAI date navigation](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/examples/datepicker-dialog/) illustrates day focus movement. Reuse kit navigation with visible labels. Avoid sizing a month from the loaded list. Use the existing Calendar Kit grid for one keyboard stop and civil-day movement following the [ARIA grid pattern](https://www.w3.org/WAI/ARIA/apg/patterns/grid/). Follow FullCalendar’s [range loading](https://fullcalendar.io/docs/events-function) and [overflow list](https://fullcalendar.io/docs/dayMaxEvents) with inclusive local dates. Read active overlapping events once from the canonical store, then page the summaries. Verify a busy day beyond the first page, partial dates, shared IDs and restoration after opening an event.

</topic>

<topic id="red-team">

A dense day can hide later rows or count shared events multiple times. Test day overflow, international midnight, month-only records, leap day, spans, missing associations and return navigation.

</topic>

<topic id="delivery">

MT-01. Offer standalone Month and Year with direct date traversal. Select an individual, group or brand, or opt into combined scope. Expose unassigned records and neutral labels.

MT-02. Resolve the full selected range independently of loaded pages. Deduplicate shared event IDs, retain uncertain and no-media events, distinguish planned dates and preserve time zones and precision.

MT-03. Exercise year to month to day to event and back. Verify keyboard, compact and wide layouts, overflow, attachments, editing, unplaced media, quick add, Import and links from Tasks and Gallery.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0384/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
