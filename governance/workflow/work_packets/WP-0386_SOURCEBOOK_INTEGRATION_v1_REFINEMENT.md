---
file_id: wp-0386-sourcebook-integration-v1-refinement
file_kind: refinement
updated_at: 2026-12-27
status: backlog
wp: WP-0386
---

<topic id="scope">

# Sourcebook | Subjects, Sources and Gallery integration

Simplify Subjects, Sources and Gallery after task and Calendar integration. Retain one path for each operation, with contextual links back to research. Complete the affected host integrations of approved reusable modules without adding a separate milestone.

Step 8 in [the operator’s sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#tasks-first). See VV-SB-POLICY-020, VV-SB-POLICY-027, VV-SB-TD-011, VV-SB-TD-016, VV-SB-POLICY-003..008, VV-SB-POLICY-026, VV-SB-TD-013. Preserve existing data, seat controls and pause. No autonomous sourcing, exhaustion flags, scoring, progress bars or notifications.

</topic>

<topic id="research">

SubjectPage.tsx embeds research between source controls and their table. Gallery and BucketBar already own selection and filing. [React state sharing](https://react.dev/learn/preserving-and-resetting-state) explains state identity across views. Keep links to one existing operation and preserve the selected task. Avoid repeating editors or branching on a person-specific layout. [React shared state](https://react.dev/learn/sharing-state-between-components) and [keyboard navigation](https://www.w3.org/WAI/ARIA/apg/patterns/tabs/) support retaining stable selection in the parent and keying each editor by subject. Reuse the same source controls and route leads to Tasks. Exercise both viewport sizes and verify independent member links after undo against the store. Sourcebook Kit 0.2.0 composes the published Research requirements API and Page Text. Keep storage, permissions and correction history in the host. Compare locked packages and replay scope and unique-credit tests against the published revision.

</topic>

<topic id="red-team">

Unlinking one performer or correcting a bucket could accidentally affect a group, brand or another module. Reconcile all retained links, paths, bytes and database entries, including records shared with other archive modules.

</topic>

<topic id="delivery">

MT-01. Keep identities, aliases and group membership in Subjects, reusable sites, accounts, links and history in Sources, and media review and filing in Gallery. Remove redundant panels while preserving direct access and Import.

MT-02. Round-trip through Tasks, Calendar, Subjects, Sources, Gallery and Import. Preserve scope, selection and independent links, including group images with multiple members, a brand with no members and shared source links.

MT-03. Verify operator corrections, undo, keyboard and model routes, hidden visual evidence, manual, package compatibility, cross-module preservation and exact consumption of affected published assets.

Follow governance/workflow/PROOF_STANDARD.md and build_rules.md. Record focused checks, commands, independent readback and unresolved cases in product/desktop/build_target/tool_artifacts/wp_runs/WP-0386/summary.md. For UI verify the packaged hidden desktop via bridge actions, audit, snapshot and dump at 800×600 and a larger size. Inspect layout, help, agent routes and errors. Keep the assigned version. Synchronize MT, WP and TASK_BOARD after evidence.

</topic>
