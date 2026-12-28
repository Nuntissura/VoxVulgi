---
file_id: VV-0399-FACIAL-MANUAL
file_kind: refinement
updated_at: "2026-12-28"
---

<topic id="manual" wp="WP-0399" status="active">

### Using Facial with Sourcebook

The operator requested clear microsteps for people and agents in the built-in manual. PRODUCT_SPEC.md WP-0317 gives both the same searchable catalog. WP-0390 governs face review and filing, WP-0391 the still-analysis extension. Use those contracts, their tested controls, receipts and the existing handoff as primary sources. Reuse agentManual.json and the Options reader. Keep one catalog per checkout, with a precise availability check for readers of builds without integrated review. Exclude new controls, asset changes, live writes and CUI-Studio development.

### Red team

A reader could confuse an external handoff with an in-app review, accept a suggestion as proof, move the wrong group image, or replay a write after losing a receipt. Identify the surface first, distinguish inference from explicit decisions, explain preview, apply and recovery, and require agents to discover current commands and verify outcomes. Avoid hard-coded model paths, secrets and unsupported shortcuts.

### Acceptance and checks

Compare labels and command names against the corresponding source. Keep numbered steps on separate lines in the existing reader and wrap long agent inputs. Check manual discovery, search and readability through the existing renderer and each JSON catalog. Verify that unrelated sections are unchanged. Link evidence to WP-0399 on the task board.

</topic>
