import assert from "node:assert/strict";
import test from "node:test";
import {
  addDays,
  dayFromText,
  dayOf,
  dayText,
  isOneLink,
  relativeDay,
  setCalendarClock,
  spanText,
  stateWords,
  todayLine,
  todayOf,
  whenChipText,
  whenLines,
  zoneWord,
  type CalendarClock,
  type EventRowAnswer,
} from "../src/features/sourcebook/calendarApi.ts";

// WP-0362 MT-05: days and times in two zones (VV-0362-POLICY-003, 006, 012; TD-007; A39 "Today and Tomorrow in both zones with an
// injected clock"). The window's offset comes from its clock (the injected one here, Intl and Date in the app), never from a
// constant; Seoul's comes from the fixed table of zones without daylight saving.
const at = (iso: string) => Date.parse(iso);
const clock = (nowIso: string, zone: string, offset: number | ((ms: number) => number)): CalendarClock =>
  ({ now: () => at(nowIso), zone: () => zone, offsetAt: typeof offset === "number" ? () => offset : offset });
const brussels = clock("2026-12-05T17:10:00Z", "Europe/Brussels", 60);
/** Brussels with its summer time: +120 from the last Sunday of March to the last Sunday of October. */
const brusselsDst = (nowIso: string) => clock(nowIso, "Europe/Brussels", (ms) => (ms >= at("2026-03-29T01:00:00Z") && ms < at("2026-10-25T01:00:00Z") ? 120 : 60));
const row = (fields: Partial<EventRowAnswer>) => ({ precision: "date", earliest_day: 20261206, latest_day: 20261206, start_ms: null, offset_min: null, zone: null, ...fields }) as EventRowAnswer;

test("today in the window's zone and in Seoul (the top line)", () => {
  assert.equal(todayOf(brussels), 20261205);
  assert.deepEqual(todayLine(brussels), { today: "Sat 5 Dec", seoul: "Sun 6 Dec 02:10" });
  const late = clock("2026-12-05T23:30:00Z", "Europe/Brussels", 60);
  assert.equal(todayOf(late), 20261206, "00:30 in Brussels is already Sunday");
  assert.deepEqual(todayLine(late), { today: "Sun 6 Dec", seoul: "Sun 6 Dec 08:30" });
  const seoul = clock("2026-12-05T17:10:00Z", "Asia/Seoul", 540);
  assert.equal(todayOf(seoul), 20261206);
});

test("Today and Tomorrow in both zones: the same day, a different day, and the operator's summer time", () => {
  const sameDay = row({ precision: "minute", start_ms: at("2026-12-06T10:00:00Z"), offset_min: 540, zone: "Asia/Seoul" });
  assert.deepEqual(whenLines(sameDay, brussels), { day: "Tomorrow", small: "Seoul 19:00 (11:00 your time)" });
  const otherDay = row({ precision: "minute", start_ms: at("2026-12-05T22:00:00Z"), offset_min: 540, zone: "Asia/Seoul" });
  assert.deepEqual(whenLines(otherDay, brussels), { day: "Tomorrow", small: "in Seoul, today 23:00 your time" });
  const today = row({ precision: "minute", earliest_day: 20261205, latest_day: 20261205, start_ms: at("2026-12-05T11:00:00Z"), offset_min: 540, zone: "Asia/Seoul" });
  assert.deepEqual(whenLines(today, brussels), { day: "Today", small: "Seoul 20:00 (12:00 your time)" });
  // In August the operator is at UTC+2: 18:00 Seoul is 11:00 in Brussels, read from the clock at that instant.
  const summer = row({ precision: "minute", earliest_day: 20260808, latest_day: 20260808, start_ms: at("2026-08-08T09:00:00Z"), offset_min: 540, zone: "Asia/Seoul" });
  assert.deepEqual(whenLines(summer, brusselsDst("2026-08-07T08:00:00Z")), { day: "Tomorrow", small: "Seoul 18:00 (11:00 your time)" });
  assert.deepEqual(whenLines(summer, brusselsDst("2026-12-05T17:10:00Z")), { day: "Sat 8 Aug 2026", small: "Seoul 18:00 (11:00 your time)" }, "a passed day shows its year");
  // No offset known: the zone's fixed offset, else Seoul (the default zone).
  assert.deepEqual(whenLines(row({ precision: "minute", start_ms: at("2026-12-06T10:00:00Z"), zone: null }), brussels), { day: "Tomorrow", small: "Seoul 19:00 (11:00 your time)" });
  assert.deepEqual(whenLines(row({ precision: "minute", start_ms: at("2026-12-06T10:00:00Z"), zone: "Asia/Tokyo" }), brussels), { day: "Tomorrow", small: "Tokyo 19:00 (11:00 your time)" });
  // The operator in Seoul sees one time.
  assert.deepEqual(whenLines(sameDay, clock("2026-12-05T17:10:00Z", "Asia/Seoul", 540)), { day: "Today", small: "Seoul 19:00" });
});

test("days without a time: a date, a month, a span, a year and an approximate day", () => {
  assert.deepEqual(whenLines(row({}), brussels), { day: "Tomorrow", small: "Seoul time" });
  assert.deepEqual(whenLines(row({ earliest_day: 20261214, latest_day: 20261214 }), brussels), { day: "Mon 14 Dec", small: "Seoul time" });
  assert.deepEqual(whenLines(row({ earliest_day: 20251130, latest_day: 20251130 }), brussels), { day: "Sun 30 Nov 2025", small: "Seoul time" });
  assert.deepEqual(whenLines(row({ precision: "month", earliest_day: 20241201, latest_day: 20241231 }), brussels), { day: "Dec 2024", small: "month" });
  assert.deepEqual(whenLines(row({ precision: "range", earliest_day: 20261214, latest_day: 20261215 }), brussels), { day: "14-15 Dec", small: "Seoul time" });
  assert.deepEqual(whenLines(row({ precision: "range", earliest_day: 20261214, latest_day: 20270102 }), brussels), { day: "14 Dec 2026 - 2 Jan 2027", small: "Seoul time" });
  assert.deepEqual(whenLines(row({ precision: "year", earliest_day: 20240101, latest_day: 20241231 }), brussels), { day: "2024", small: "year" });
  assert.deepEqual(whenLines(row({ precision: "approximate", earliest_day: 20251127, latest_day: 20251203 }), brussels), { day: "about Sun 30 Nov 2025", small: "Seoul time" });
  assert.equal(spanText(20251214, 20251215, 20261205), "14-15 Dec 2025");
});

test("the add line's When chip: day and both times; the operator's day when it differs; month and span", () => {
  const w = (value: string, precision: string) => ({ value, precision, timezone: "Asia/Seoul", basis: null, confidence: null }) as never;
  assert.equal(whenChipText({ start: w("2026-12-06T19:00:00+09:00", "minute"), end: null, bounds: { earliest: 20261206, latest: 20261206 }, start_ms: at("2026-12-06T10:00:00Z"), offset_min: 540, zone: "Asia/Seoul", text: "" }, brussels),
    "Sun 6 Dec 2026 19:00 Seoul (11:00 your time)");
  assert.equal(whenChipText({ start: w("2026-12-06T07:00:00+09:00", "minute"), end: null, bounds: { earliest: 20261206, latest: 20261206 }, start_ms: at("2026-12-05T22:00:00Z"), offset_min: 540, zone: "Asia/Seoul", text: "" }, brussels),
    "Sun 6 Dec 2026 07:00 Seoul (Sat 5 Dec 23:00 your time)");
  assert.equal(whenChipText({ start: w("2026-12", "month"), end: null, bounds: { earliest: 20261201, latest: 20261231 }, start_ms: null, offset_min: null, zone: null, text: "" }, brussels), "Dec 2026");
  assert.equal(whenChipText({ start: w("2026-12-14", "date"), end: w("2026-12-15", "date"), bounds: { earliest: 20261214, latest: 20261215 }, start_ms: null, offset_min: null, zone: null, text: "" }, brussels), "14-15 Dec 2026");
});

test("days: the KST midnight, real days, leap years, day words; zones as words", () => {
  assert.equal(dayOf(at("2026-12-05T14:59:00Z"), 540), 20261205);
  assert.equal(dayOf(at("2026-12-05T15:00:00Z"), 540), 20261206, "KST midnight");
  assert.equal(dayOf(at("2026-12-05T23:00:00Z"), 60), 20261206);
  assert.equal(addDays(20241228, 7), 20250104);
  assert.equal(addDays(20240301, -1), 20240229);
  assert.equal(dayFromText("2024-02-29"), 20240229);
  assert.equal(dayFromText("2026-02-29"), null);
  assert.equal(dayFromText("2026.12.14"), 20261214);
  assert.equal(dayText(20251130), "Sun 30 Nov 2025");
  assert.equal(relativeDay(20261206, 20261205), "Tomorrow");
  assert.equal(relativeDay(20261214, 20261205), "Mon 14 Dec");
  assert.equal(relativeDay(20270120, 20261205), "Wed 20 Jan 2027");
  assert.deepEqual(["Asia/Seoul", "KST", "Asia/Tokyo", "UTC", "America/Los_Angeles", null].map(zoneWord), ["Seoul", "Seoul", "Tokyo", "UTC", "Los Angeles", "Seoul"]);
});

test("state words of a row: old job, notes (five words, a passed date proves nothing, gone), plain unconfirmed, confirmed", () => {
  const base = { confirm_state: "unconfirmed", vault_status: null, status_word: null, passed_unproven: false } as const;
  assert.deepEqual(stateWords({ ...base, origin: "job" }), { text: "Unconfirmed, from your old job", tone: "amber" });
  assert.deepEqual(stateWords({ ...base, origin: "quick" }), { text: "Unconfirmed", tone: "amber" });
  assert.deepEqual(stateWords({ ...base, origin: "quick", confirm_state: "confirmed" }), { text: "", tone: "" });
  assert.deepEqual(stateWords({ ...base, origin: "vault", status_word: "Happened" }), { text: "From your notes: Happened", tone: "notes" });
  assert.deepEqual(stateWords({ ...base, origin: "vault", status_word: "Coming up", passed_unproven: true }), { text: "From your notes: Coming up (date passed, not confirmed as happened)", tone: "notes" });
  assert.deepEqual(stateWords({ ...base, origin: "vault" }), { text: "No longer in your notes", tone: "grey" });
});

test("a pasted text is a link only when it is exactly one http or https URL of at most 2,048 characters", () => {
  assert.equal(isOneLink("https://example.org/notice/mma"), true);
  assert.equal(isOneLink("  http://example.org  "), true);
  assert.equal(isOneLink("see https://example.org"), false);
  assert.equal(isOneLink("https://a.org https://b.org"), false);
  assert.equal(isOneLink("ftp://example.org"), false);
  assert.equal(isOneLink("javascript:alert(1)"), false);
  assert.equal(isOneLink(`https://example.org/${"a".repeat(2_030)}`), false);
  assert.equal(isOneLink("MMA red carpet 251130"), false);
});

test("the app's clock reads the zone from Intl and the offset from Date; tests inject theirs", () => {
  setCalendarClock(null);
  assert.equal(typeof todayOf(), "number");
  setCalendarClock(brussels);
  assert.equal(todayOf(), 20261205);
  setCalendarClock(null);
});
