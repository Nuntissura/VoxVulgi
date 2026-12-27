---
file_id: wp-0372-store-text-exactly-refinement
file_kind: refinement
updated_at: 2026-12-13
status: done
---

<topic id="scope" wp="WP-0372" status="done" summary="What the packet does and why">

# Scope

Contract: `WP-0372_STORE_TEXT_EXACTLY_v1.json`. Stub of 2026-12-04 from WP-0361 (decision D-2026-12-04-wp0361-typed-strings); written out ahead on 2026-12-12 at 9687f5c on the operator's request. Needs the operator's go before it starts (the stub says so).

For a reader with no context:

- VoxVulgi stores its data in SurrealDB 4.0.1 and sends values as JSON parameters over the `/rpc` route. The server reads a JSON string that fully looks like a date (`2004-02-29`), a record id (`a:b`, `instagram:odd_youth`) or a uuid as that type, not as text. So a note that is exactly "2004-02-29" comes back as "2004-02-29T00:00:00Z", and a source link "instagram:odd_youth" is stored as a record reference.
- Many engine paths and newer Sourcebook code already protect text with a `~` prefix that the query strips (`string::slice($v,1)`). Sourcebook notes, tag and album names, subject names and source labels and links do not.
- This packet lists every text field, fixes the exposed ones with one proven mechanism, tests each field with the risky shapes, and counts, on a copy of the operator's store and without writing to it, how many stored values are already affected.

</topic>

<topic id="research" wp="WP-0372" summary="Research basis">

# Research basis

- Probes on the pinned 4.0.1 server: `wp_runs/WP-0361/mt03/sql_probe/` (probe1 text literals; probe3 uuid params arrive as uuid; probe6 which shapes coerce; probe7 what is stored) and `wp_runs/WP-0363/s2/rpc_typing_probe.json` (/rpc params coerce; the same values as /sql literals stay strings).
- Mechanism (surrealdb-core 3.2.0 source in the local cargo registry, matching the 4.0.1 probes): the JSON RPC decoder re-parses strings with `legacy_strands` (record id, then datetime, then uuid); the CBOR format keeps text as text and types values only through CBOR tags.
- Strict or no-coercion option: none in 4.0.1; the JSON decoder hard-codes `legacy_strands: true` at tag v4.0.1 (C6, 2026-12-13; `wp_runs/WP-0372/probes/summary.md`).
- Existing pattern: the `~` guard (VV-0362-TD-010; engine `bind_literal_text_fields`).

Options and default: guard every text field behind a typed port wrapper (A + C) keeps today's id reads, which rely on uuid-shaped strings arriving as uuids; CBOR (B) removes the class at the transport but changes every id binding.

</topic>

<topic id="red-team" wp="WP-0372" summary="Red team">

# Red team

| Risk or failure | Minimum control |
|---|---|
| The fix breaks id reads that rely on coercion | option A+C by default; id read tests (A06) |
| A field is missed | inventory of every write path (A02); a probe test keeps documenting raw behaviour (A05) |
| Lookups by fold stop matching old typed rows | fold and find tests before and after (A07); live-copy counts (A09) |
| The live-copy check writes to the operator's store | copy only when agreed; isolated server root; listings and hashes before and after (A09) |
| Restore re-creates typed values | restore drill with risky shapes (A08) |

</topic>

<topic id="spec-plan" wp="WP-0372" summary="Spec rules to write at start">

# Spec plan

VV-0372-TD rules: the inventory and each field's state; the chosen mechanism and where it lives; the test shapes; retirement of VV-0362-TD-010's exposure sentence; how new fields in later packets must store text.

</topic>

<topic id="review-1" wp="WP-0372" summary="Independent review 1 and how it was applied">

# Review 1 (2026-12-12)

WP-0372 PASS after minors (facts verified: probes, transport, pin, exposed fields). Applied as `D-2026-12-12-wp0372-review-1`: A01 owned by MT-01 with an S0 spec step; the per-field default recorded as an amendment of the stub's 'transport-level' wording; a safety copy cannot show engine fields; the every-packet screen and manual items do not apply.

</topic>

<topic id="review-2" wp="WP-0372" summary="Recheck of review 1 and how it was applied">

# Review 2 (recheck, 2026-12-12)

Recheck PASS with minors, applied as `D-2026-12-12-wp0372-review-2`: open decision 1 rewritten; the live-copy check uses the store folder (a safety copy cannot count engine fields); version wording.

</topic>
