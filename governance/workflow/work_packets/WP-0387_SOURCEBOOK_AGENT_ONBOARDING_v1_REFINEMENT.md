---
file_id: wp-0387-sourcebook-agent-onboarding-v1-refinement
file_kind: refinement
updated_at: 2026-12-28
---

<topic id="scope" wp="WP-0387">

# Sourcebook agent onboarding and task initialization

First in the [follow-up sequence](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#agent-research-follow-up). Implements VV-SB-POLICY-028–030 and VV-SB-TD-017–018, building on WP-0380/0381 and WP-0386. A fresh agent uses the documented installed bridge and seat flow, identifies the named task and starts from its durable brief. Missing identities can be resolved or created within existing authority. A group and its member have separate identities and links. Keep existing unadopted work, independent target revisions and public announcement evidence.

## Research basis

`vv/src/agent.rs` already maps task save and job resume/amend; `sourcebook_jobs.rs` dispatches task list/save and requirement reads. Take the selected task from these existing operations into TaskManager and the manual. W3C PROV distinguishes an activity from the agent and its source entity. Google's event markup preserves status, date and location as explicit event facts. Reuse attributed research and Calendar events with separate member evidence. An announcement with a scheduled date supplies a lead only. Reject auto-adoption, inferred membership credit and example values as hidden defaults. Verify fresh and repeated onboarding, independent group links, target amendment, restart and announcement status. [W3C PROV Data Model](https://www.w3.org/TR/prov-dm/) · [Google Event structured data](https://developers.google.com/search/docs/appearance/structured-data/event)

## Red team

- An agent books a group announcement as confirmed attendance. Require explicit evidence for the subject and keep future announcements separate.
- Onboarding replays after a dropped response or another agent edits the brief. Verify operation identity, expected revision, unchanged prior credits, and the same task on resume.
- The example targets trigger live work or roll earlier credits into an additive target. Exercise them without live execution and verify independent stored criteria and zero invented credit.

</topic>
