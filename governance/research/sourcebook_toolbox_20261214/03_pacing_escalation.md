---
file_id: sourcebook-toolbox-pacing-escalation
file_kind: research_report
updated_at: 2026-12-16
wp: WP-0373
author: builder subagent of WP-0373 MT-02; design topics revised the same day after review 1 (R1 to R12) and the lead's decisions
---

<topic id="sources-checked" wp="WP-0373" summary="What was read on 2026-12-16 and what could not be read">

# Sources checked (read 2026-12-16)

Read at the source, through a web fetch that answers questions about the page (not a byte copy):

1. Scrapy AutoThrottle, source: `https://raw.githubusercontent.com/scrapy/scrapy/master/scrapy/extensions/throttle.py`
2. Scrapy AutoThrottle, documentation: `https://docs.scrapy.org/en/latest/topics/autothrottle.html`
3. Scrapy issue 4424 "Adjust throttling for 429 response codes" (open, 2020-03-13): `https://github.com/scrapy/scrapy/issues/4424`
4. Colly rate limit, source: `https://raw.githubusercontent.com/gocolly/colly/master/http_backend.go`
5. Crawlee for Python, `ThrottlingRequestManager` and `_DomainState` API pages: `https://crawlee.dev/python/api/class/ThrottlingRequestManager`, `https://crawlee.dev/python/api/class/_DomainState`
6. Netflix concurrency-limits, `AIMDLimit.java`: `https://raw.githubusercontent.com/Netflix/concurrency-limits/main/concurrency-limits-core/src/main/java/com/netflix/concurrency/limits/limit/AIMDLimit.java`
7. RFC 9110 section 10.2.3 Retry-After: `https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.3`
8. RFC 6585 section 4, status 429: `https://www.rfc-editor.org/rfc/rfc6585.html`
9. spring-boot-admin issue 2897 "Backoff retry delay in status check is increasing to hours rendering services offline": `https://github.com/codecentric/spring-boot-admin/issues/2897`
10. The sibling note `02_field_research.md` (gallery-dl `sleep-429`, SearXNG suspension times), and the asset itself at the VoxVulgi pin `513b686` (`assets/host-pacing-gate`, unchanged up to `ef0922e8`).

Not read, so nothing below rests on them:

- Crawlee for JavaScript `ThrottlingRequestManagerOptions`, the Crawlee `session.ts` source and the Crawlee Python guide "request throttling": all three answered 404 to the fetch.
- UNVERIFIED: that the Crawlee backoff multiplier is exactly 2. The API page says "exponential backoff" from `base_delay` to `max_delay` without the factor; only a search summary said "doubling".

</topic>

<topic id="patterns-found" wp="WP-0373" summary="How the field paces per host and reacts to refusals">

# Patterns found

- **Scrapy AutoThrottle [1][2].** One delay per download slot (a slot is a domain by default). After each response: `target = latency / AUTOTHROTTLE_TARGET_CONCURRENCY`, `new = max(target, (old + target) / 2)`, clamped to `[DOWNLOAD_DELAY, AUTOTHROTTLE_MAX_DELAY]` (defaults: start 5 s, max 60 s). A non-200 answer may raise the delay and never lowers it. The file has no word about 429 or `Retry-After`. Issue [3] is the open request to add that: a fast 429 looks healthy to a latency rule, and a maintainer notes that the scope of a 429 should default to the domain.
- **Colly [4].** `LimitRule { DomainRegexp, DomainGlob, Delay, RandomDelay, Parallelism }`. The delay plus a random part runs after each request while the slot is still held, so requests to a domain are spaced from the end of the previous one. No 429, `Retry-After` or backoff handling.
- **Crawlee Python [5].** Per-domain state: `backoff_until`, `consecutive_429_count`, `backoff_decays_at`, `crawl_delay`. `record_domain_delay(url, retry_after)`: exponential backoff from `base_delay` (2 s) to `max_delay` (60 s); a positive `Retry-After` "takes priority". `record_success` resets the consecutive count at once, and the count also decays after a quiet window. `max_domain_stall` (900 s) stops a crawl that is refused all the time.
- **AIMD, Netflix `AIMDLimit` [6].** On a drop or timeout the limit is multiplied by `backoffRatio` (0.9, allowed 0.5 to 1.0); otherwise it rises by 1, and only while in-flight is at least half the limit. Fast down, slow up, inside `[minLimit, maxLimit]`.
- **RFC 9110 10.2.3 [7].** `Retry-After = HTTP-date / delay-seconds`, `delay-seconds = 1*DIGIT`; defined for 503 and 3xx. **RFC 6585 4 [8].** A 429 MAY carry `Retry-After`; how the server counts (per resource, server, user) is not defined; a 429 must not be cached.
- **Backoff that never recovers [9].** The delay grew with every timeout and was never reset after good checks; after two weeks services showed offline for hours. The fix was a maximum (60 s) and processing the latest tick. **Backoff that recovers too fast:** the asset at the pin and Crawlee's `record_success` [5] both clear the level at the first success, so a site that refuses every Nth request is hit at full pace again and again.
- **First wait by kind of refusal [10].** SearXNG suspends an engine 180 s after a 429 or access denied and 3600 s after a CAPTCHA; gallery-dl waits 60 s after a 429 and does not retry a 403.

</topic>

<topic id="reused" wp="WP-0373" summary="What the design takes from the field and from the asset">

# What is reused

- From the asset at the pin, unchanged: the injected `Clock`, `HostStore` and `HostRecord`, the interval from the end of the previous request (the Colly shape), jitter as a percentage, the `Retry-After` parser and its clamps, the doubling wait with a maximum.
- From Scrapy: one pace per slot inside a floor and a ceiling; a refusal may only slow the slot.
- From Crawlee: `Retry-After` wins over the computed backoff; the per-domain record carries the backoff state.
- From AIMD: slow down by a factor at once, recover in small steps on proof of health (here: one level per 100 clean requests). The ceiling on the level is what [9] lacked: the level stops rising where every gap of the host is at its maximum.
- From Crawlee (`backoff_decays_at`): a quiet window also counts as recovery. Here it is optional, one level per period (lead decision after review 1).
- From SearXNG: a first wait per kind of refusal (plain "slow down" shorter than "blocked").

</topic>

<topic id="rejected" wp="WP-0373" summary="Options that were not taken and why">

# Rejected options

- **Latency-driven delay (AutoThrottle).** It does not see a fast 429 [3]; VV-0373-POLICY-024 asks for a rule on refusals.
- **Reset on the first success** (asset at the pin, Crawlee `record_success`). It recovers too fast; the policy asks for 100 clean requests per level. Kept only for a gate without a pace configuration.
- **Additive step back in seconds** (literal AIMD). The policy says "steps back one level"; halving mirrors the doubling and needs one stored number.
- **Step back by elapsed time as the only rule.** A quiet host proves nothing about the site, so clean requests stay the main rule; the lead added time as a second, optional rule (`step_back_every`) so that a site nobody visits does not stay slow for ever.
- **One lock for all hosts around the store calls** (first version). A slow store call for one host stopped every other host (review R2); replaced by one lock per host.
- **Comparing the doubled gap in the setter's check** (first version). At a class maximum a lower set gap gives the same gap now and faster gaps after every step back (review R1); the check now compares the set gaps before doubling.
- **A stored outbox of facts.** The asset would need its own durable queue; a stored counter (`pace_seq`) lets the consumer see a missed fact at the cost of one integer (review R3).
- **One level for gap and wait.** The gap reaches 120 s after 6 to 7 doublings, the wait reaches one day after 8; one number would either cap the wait early or leave levels where a step back changes no gap.
- **A level per request class.** A refusal is about the host, and VV-0373-TD-016 names one slow level.
- **A callback or the asset writing the notice.** The asset must not know VoxVulgi; a returned fact is deterministic and testable.
- **Accept a faster setting and hold it back until the escalation ends.** The setter would see success and no effect; a refusal with the numbers is clearer.
- **New fields in `GateConfig`.** It would break every consumer's struct literal; `Gate::with_pace` leaves `Gate::new` and `GateConfig` untouched.

</topic>

<topic id="selected-design" wp="WP-0373" summary="State machine, record fields and API of host_pacing_gate 0.2.0">

# Selected design (asset `host_pacing_gate` 0.2.0, after review 1)

Opt-in through `Gate::with_pace(config, pace, store, clock)`. `Gate::new` keeps the rules of the pin.

**Configuration (`PaceConfig`), all numbers from the consumer:** `gap_bounds` per request class (`min` above zero, the class interval inside; `max` is also the ceiling of the doubling), `first_wait_bounds` (`max` at most `refusal_max_wait`), `wait_classes` (`name`, `statuses`, `first_wait` inside the bounds), `step_back_after`, `step_back_every` (optional). VoxVulgi's values: page 0.5 to 120 s, picture 0.25 to 120 s, first wait 1 min to 1 day, `slow_down` = 429 and 503 with 10 min, `blocked` = 403 or a named challenge page with 1 h, 100 clean requests, one day.

**Record fields added to `HostRecord`** (defaults empty, `None`, 0): `gap_ms` (class to ms), `first_wait_ms` (wait class to ms), `set_by`, `set_at_ms`, `slow_level`, `clean_requests`, `wait_class`, `pace_seq`, `level_changed_ms`. The old `wait_level`, `wait_until_ms`, `wait_reason`, `wait_status` keep their meaning. The asset has no stored format: the consumer's store maps the fields, and `check_host_store` tests that it keeps all of them.

**Derived values.** `base(class)` = the set gap or the class interval. `gap(class) = min(base * 2^slow_level, max)`. `wait = min(first * 2^(wait_level - 1), refusal_max_wait)` with `first` = the first wait set for the host for that wait class, else the wait class's, else `refusal_first_wait`. The slow level in use is the stored one, at most the highest level any host can reach (smallest allowed gap doubled to its maximum). "Escalated" = `slow_level > 0` or `wait_level > 0`, one rule for the state, the setter and the counting.

**States and transitions**

| From | Event | To | Effect | Fact |
|---|---|---|---|---|
| any | `set_pace` that names nothing | same | nothing saved, `set_by` kept | none (answers `PaceState`) |
| normal | `set_pace`, all values inside bounds | normal | store values, `set_by`, `set_at_ms` | none |
| any | `set_pace`, unknown class or a value outside bounds | same | nothing saved | `PaceError` |
| escalated | `set_pace` with a base below the present base of a class, or a shorter first wait | same | nothing saved | `FasterThanEscalated`, `ShorterWaitWhileEscalated` |
| escalated | `set_pace` as slow as now or slower | same | stored; doubling stays on top; slow level kept | none |
| normal or escalated | refusal | waiting, escalated | `wait_level + 1`; `slow_level + 1` while a class is below its maximum; `clean_requests = 0`; `wait_class`; `pace_seq + 1`; `level_changed_ms = now`; wait from `Retry-After` (clamped) or from the level; a running wait that ends later is kept | `Escalated` (returned), with `unknown_wait_class` when the named class does not exist |
| waiting | success | waiting | nothing | none |
| waiting | wait passes, request granted | escalated | requests run at the escalated gap | none |
| escalated | success, count below `step_back_after` | escalated | wait fields cleared, `clean_requests + 1` | none |
| escalated | success number `step_back_after`, `slow_level - 1 > 0` | escalated | both levels minus 1, count 0, `pace_seq + 1`, `level_changed_ms = now` | `SteppedBack` (returned) |
| escalated | success number `step_back_after`, `slow_level - 1 = 0` | normal | levels 0, `wait_class` and `level_changed_ms` cleared, `pace_seq + 1` | `ReturnedToNormal` (returned) |
| escalated, wait ended | `acquire`, `try_acquire` or `succeeded` (not `pace`, which never saves) when `step_back_every` has passed since the later of `level_changed_ms` and the end of the wait | escalated or normal | the same step back, once per period | `SteppedBack` or `ReturnedToNormal` with `by_time`, through `take_changes` |
| escalated | success that clears a passed wait | escalated | the end of the wait is kept in `level_changed_ms` when it is later | none |
| escalated | such a call when `level_changed_ms` is missing or ahead of the clock | same | `level_changed_ms = now` | none |
| normal | success | normal | nothing saved | none |

**Pacing after a change.** A start time is stored with the gap it was drawn with and drawn again when the gap differs; the grant compares the gap once more under the host's lock and starts over when it changed (review R5).

**Locks.** One lock per host from load to save, taken after the slot lock is released, never while a caller waits for its turn (review R2).

**API added:** `Gate::with_pace`, `Gate::refused(host, &Refusal { status, retry_after, wait_class })`, `Gate::succeeded(host)`, `Gate::take_changes()`, `Gate::set_pace(host, &PaceRequest { gaps, first_waits, set_by })`, `Gate::pace(host)`, `check_host_store(store, host, classes, wait_classes)`; types `PaceConfig`, `Bounds`, `WaitClass`, `Refusal`, `PaceRequest`, `PaceError`, `PaceState`, `ClassPace`, `WaitPace`, `PaceChange`, `PaceChangeKind`, `GapChange`. `record_refusal` and `record_success` stay and call the new ones.

</topic>

<topic id="risks" wp="WP-0373" summary="Risks with their mitigations">

# Risks and mitigations

- **Never recovers [9].** Mitigation: the slow level stops rising where every gap of the host is at its maximum; a stored level above the highest reachable one is read as that one; every `step_back_after` clean requests lower it; with `step_back_every` a quiet period lowers it too; tests of a stored level of 200 and of the quiet period.
- **Recovers too fast.** Mitigation: one level per 100 clean requests or per quiet period, the count returns to 0 at every refusal, nothing counts and no time step is made during a wait.
- **A setter undoes the escalation.** Mitigation: while escalated the set gaps are compared before doubling and first waits may not get shorter; tests at level 1 and at a class maximum (review R1).
- **A setter and a running request overwrite each other's record.** Mitigation: load-change-save is serialised per host inside the process; test with two threads. Not covered: two processes on one store (same limit as at the pin).
- **A request runs at the old gap right after a change.** Mitigation: start times carry their gap and the grant checks it again; test with a writer between the read and the grant (review R5).
- **A crash between the gate's save and VoxVulgi's notice loses a notice.** Mitigation: `pace_seq` in the record and in every fact; the consumer compares the last number it noticed with `pace(host)`. The fact itself is not stored (review R3).
- **Facts of a step back by time are not returned by the call that made them.** They wait in memory for `take_changes`; a consumer that sets `step_back_every` must call it. `pace_seq` covers a restart in between. `pace` never saves and makes no such step (review 2, N2), so a read-only command can call it.
- **A store that reads a missing value as 0.** `check_host_store` makes a second round trip with a default record and names the field (review 2, N1).
- **A clock set back and forward again** can bring one step back by time early (review 2, N4, accepted and written in the README limits).
- **A step back by time before the site has been tried again.** Mitigation (lead decision): the quiet period counts from the later of the last change of level and the end of the wait, so a host always has one full period after its wait; test with a one-day wait and a one-day period.
- **A refusal with a short Retry-After during a long wait.** Mitigation: on a paced gate the later end stays (review R6).
- **The bounds change after a value was set.** Mitigation: stored values are used clamped into the present bounds; test.
- **A challenge page has no status of its own.** Mitigation: `Refusal::wait_class` names the class; an unknown name falls back to the status, the refusal is still recorded and the name comes back in the fact (review R11).
- **The consumer's store drops new fields.** `HostRecord` gains nine fields and has no serialisation in the asset; a store that only compiles would lose levels at every load without an error. Mitigation: `check_host_store` for the consumer's test; `voxvulgi_gates/src/pace.rs` needs nine new values in `sb_host` with the pin move (review R4).
- **Not compiled yet.** The compile gate was closed; code and tests were checked by reading only, by the builder and by one independent reviewer. The first cargo run is the proof.

</topic>

<topic id="validation-plan" wp="WP-0373" summary="How the asset change and the later adoption are proven">

# Validation plan

1. In the asset worktree, folder `assets/host-pacing-gate`: `cargo +1.91.1 test --offline`. `tests/gate.rs` (the test file of the pin, unchanged) proves the unchanged default consumer; `tests/pace.rs` (35 tests) proves each transition of the table, the bounds, the caps, `Retry-After`, a running wait that is not shortened, the first wait by status and by name, the step back and its floor, the setter during an escalation and at a class maximum, a slower gap that keeps the level, an empty request, the stale-gap case, two threads on one host, a record with only the old fields, `check_host_store`, stored values outside the bounds, the step back by time, a clock that went back, the configuration check and store failures. `tests/retry_after.rs` is unchanged.
2. `cargo +1.91.1 clippy --offline --all-targets` in the same folder.
3. `python repo-governance/scripts/asset_catalog.py check` from the asset repository root (already PASS in the worktree).
4. Independent review of the asset diff before publication; then publication through the create-assets helper and a fresh read of the published revision.
5. After the pin moves in `voxvulgi_gates/Cargo.toml`: the VoxVulgi gate tests with the nine new values in `sb_host`, one test that calls `check_host_store` on `SbHostStore`, and the notice rows of VV-0373-TD-017 written from `PaceChange` and from `take_changes`, with the last noticed `seq` per site.

</topic>
