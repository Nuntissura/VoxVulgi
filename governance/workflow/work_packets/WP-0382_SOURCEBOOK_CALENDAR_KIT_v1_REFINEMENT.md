---
file_id: wp-0382-sourcebook-calendar-kit-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0382
---

<topic id="scope">

# Sourcebook | Calendar Kit logic and GUI

Supply reusable Calendar Kit logic and GUI through the verified Portal owners. Sourcebook Kit extraction runs in parallel from step one. Keep reusable modules independently consumable from other Rust projects. The ordered dependency governs desktop integration, not early asset discovery and isolated work.

Step 4 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-020, VV-SB-POLICY-027, VV-SB-TD-011, VV-SB-TD-016, VV-SB-POLICY-022, VV-SB-TD-013..014, VV-0362-POLICY-005..009. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

Portal search found no civil calendar among 102 candidates. Media timing and packet boards cannot own a date grid. Use isolated Rust modules and kit composition at the three new draft revisions (r1). [APG date navigation](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/examples/datepicker-dialog/) informs one tab stop and arrows, Home and End. [Chrono civil dates](https://docs.rs/chrono/latest/chrono/naive/struct.NaiveDate.html) and [daygrid](https://github.com/fullcalendar/fullcalendar/tree/main/packages/daygrid) inform day arithmetic and week layout. Keep precision and zone labels intact, avoid timestamp conversion and false days for unknown dates. Check leap boundaries, spans, duplicate IDs, keyboard behavior and narrow/wide hidden views against canonical records.

CalendarTab.tsx, YearStrip.tsx and timeline.rs already perform date selection, paging and event projection. [Cargo workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html) let related packages share infrastructure. [FullCalendar list](https://fullcalendar.io/docs/list-view) and [multi-month](https://fullcalendar.io/docs/multimonth-grid) demonstrate separate presentations. Compare verified Portal assets first. Reject a host fork, a monolithic desktop dependency and parallel date stores.

</topic>

<topic id="red-team">

An asset may drag in host state or conflict with another consumer. Check dependency graph, installation in isolation and actual host use. Stop on ownership or pin conflicts. Keep rollback independent of user records.

</topic>

<topic id="delivery">

MT-01. Verify authorized Portal ownership and exact revisions with create-assets. Inspect candidates and active work before editing. Record reuse or missing capabilities in the owning session. Keep unrelated pins stable.

MT-02. Prove standalone Rust calendar logic and reusable GUI. Exercise date precision, leap years, time zones, event identity, multiple events, list and range selection, keyboard navigation and a compact layout. Keep host policy and storage outside.

MT-03. Validate owner and affected consumers at the exact candidate. Require independent review, guarded publication, reread, explicit VV adoption and rollback checks. Verify existing desktop event navigation and calendar round trips after integration.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0382/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
