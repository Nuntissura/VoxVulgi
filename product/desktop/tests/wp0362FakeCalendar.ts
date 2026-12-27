import { createAdoptFake } from "./wp0365FakeAdopt.ts";

/**
 * WP-0362 MT-05 test support (not a test file): the WP-0365 stateful fake extended with every sourcebook.calendar.* command of
 * interface.commands of governance/workflow/work_packets/WP-0362_SOURCEBOOK_CALENDAR_v1.json, the extended gallery.page, .count
 * and item.get, and their runs through sourcebook.run.status. Answers carry only the fields interface.commands names. The example
 * events are the mock-up's (governance/mockups/WP-0362/calendar.html); today is Sat 5 Dec 2026 18:10 in Brussels (UTC+1).
 */
export const NOW = Date.UTC(2026, 11, 5, 17, 10);
export const TODAY = 20261205;
/** The window's clock in Brussels in December (UTC+1, no change in these tests). */
export const BRUSSELS = { now: () => NOW, zone: () => "Europe/Brussels", offsetAt: () => 60 };
/** A stable 64-hex id of a seed (eight FNV-1a rounds over the whole seed). */
export function hex(seed: string): string {
  let out = "";
  for (let round = 0; round < 8; round += 1) {
    let hash = 0x811c9dc5 ^ (round * 0x9e3779b1);
    for (const char of `${round}:${seed}`) { hash ^= char.codePointAt(0)!; hash = Math.imul(hash, 0x01000193); }
    out += (hash >>> 0).toString(16).padStart(8, "0");
  }
  return out;
}

type When = { value: string; precision: string; timezone: string | null; basis: string | null; confidence: string | null };
type Ev = {
  can_confirm?: boolean; timeline_state?: string; evidence_url?: string; career_phase?: string; published_on?: string;
  event_id: string; name: string; other_names: string[]; kind: string; precision: string; earliest_day: number; latest_day: number; start_ms: number | null; offset_min: number | null;
  zone: string | null; venue: string | null; city: string | null; confirm_state: "confirmed" | "unconfirmed"; origin: "quick" | "job" | "vault" | "agent"; label_basis: string | null; folded: boolean;
  vault_status: string | null; status_word: string | null; passed_unproven: boolean; subjects: string[]; state: "active" | "deleted" | "merged"; merged_into: string | null; rev: number;
  when: { start: When; end: When | null }; raw: { source_label: string; rows: string[]; truncated: boolean }; import_id: string | null; field_edited_by_operator: boolean;
};
type Placement = { state: "by_date" | "confirmed" | "rejected" | "withdrawn"; how: string; named: boolean };
type Attachment = { attachment_id: string; event_id: string; kind: "link" | "picture"; link: string | null; scrape_id: string | null; type: string | null; size: number | null; state: string; added_at_ms: number; bytes: Uint8Array | null };
type Change = { apply: () => void; revert: () => void };

const when = (value: string, precision: string, zone: string | null = null): When => ({ value, precision, timezone: zone, basis: null, confidence: null });
const isVideo = (item: { media_path: string }) => item.media_path.endsWith(".mkv");

export function createCalendarFake(count = 120) {
  const base = createAdoptFake(count);
  const events = new Map<string, Ev>();
  const placements = new Map<string, Placement>();
  const attachments = new Map<string, Attachment>();
  const parts = new Map<string, Uint8Array[]>();
  const runChanges = new Map<string, Change[]>();
  const parseAnswers = new Map<string, unknown>();
  const cal = {
    imports: [] as Array<Record<string, unknown>>,
    notes: { folder: null as string | null, state: "not_set", reason: null as string | null, events: 0, planned: 0, not_dated: 0, gone: 0, unmatched: [] as Array<{ vault_id: string; label: string }>, read_at_ms: null as number | null },
    unplaced: { groups: [] as Array<Record<string, unknown>>, over_limit: false, pages: new Map<string, string[]>() },
    nearestDays: {} as Record<string, unknown[]>,
    attachPreview: null as Record<string, unknown> | null,
    importReport: null as Record<string, unknown> | null,
    runningReads: 0,
    notesSetRefusal: null as string | null,
    importStartFailure: null as { code: string; message: string } | null,
    nextRunId: 0,
  };

  function addEvent(event: Partial<Ev> & Pick<Ev, "name" | "earliest_day">): string {
    const id = event.event_id ?? hex(event.name);
    const day = event.earliest_day;
    const iso = `${Math.floor(day / 10_000)}-${String(Math.floor(day / 100) % 100).padStart(2, "0")}-${String(day % 100).padStart(2, "0")}`;
    events.set(id, {
      event_id: id, name: event.name, other_names: [], kind: "other", precision: "date", latest_day: day, start_ms: null, offset_min: null, zone: null, venue: null, city: null,
      confirm_state: "confirmed", origin: "quick", label_basis: "operator", folded: false, vault_status: null, status_word: null, passed_unproven: false, subjects: [], state: "active",
      merged_into: null, rev: 1, when: { start: when(iso, event.precision ?? "date", event.zone ?? null), end: null }, raw: { source_label: "", rows: [], truncated: false }, import_id: null,
      field_edited_by_operator: false, ...event,
    } as Ev);
    return id;
  }
  function place(eventId: string, itemIds: string[], state: Placement["state"], how = "upload_date", named = false) {
    for (const item of itemIds) placements.set(`${eventId}.${item}`, { state, how, named });
  }
  function attach(eventId: string, kind: "link" | "picture", value: string, bytes: Uint8Array | null = null) {
    const id = hex(`${eventId}.${value}`);
    attachments.set(id, { attachment_id: id, event_id: eventId, kind, link: kind === "link" ? value : null, scrape_id: kind === "picture" ? hex(value) : null, type: kind === "picture" ? "png" : null, size: bytes?.length ?? null, state: "active", added_at_ms: NOW, bytes });
    return id;
  }

  /** The mock-up's events for one subject (Summer), with placements on MMA red carpet and the other picture events. */
  function seedCalendar(subjectId: string | null = null) {
    const subjects = subjectId ? [subjectId] : [];
    const ids = base.items.map((item) => item.id);
    const yes24 = addEvent({ name: "Yes24 fansign", kind: "fansign", earliest_day: 20261206, precision: "minute", start_ms: Date.UTC(2026, 11, 6, 10), offset_min: 540, zone: "Asia/Seoul", venue: "Yes24 Live Hall", city: "Seoul", subjects });
    attach(yes24, "link", "https://example.org/notice/yes24");
    addEvent({ name: "Airport departure", kind: "airport", earliest_day: 20261206, precision: "minute", start_ms: Date.UTC(2026, 11, 5, 22), offset_min: 540, zone: "Asia/Seoul", venue: "Incheon Airport", origin: "vault", label_basis: "vault", confirm_state: "unconfirmed", vault_status: "announced", status_word: "Coming up", subjects,
      raw: { source_label: "Your notes, planned events log", rows: ['{"occurrence_id": "KTL-OCC-1", "sequence": 2, "transition": "confirmed"}'], truncated: false } });
    addEvent({ name: "Year-end music festival", kind: "festival", earliest_day: 20261214, latest_day: 20261215, precision: "range", venue: "Gocheok Sky Dome", city: "Seoul", subjects });
    addEvent({ name: "ODD YOUTH showcase", kind: "concert", earliest_day: 20261201, latest_day: 20261231, precision: "month", subjects });
    const mma = addEvent({ name: "MMA red carpet", other_names: ["2025 MMA 레드카펫"], kind: "broadcast", earliest_day: 20251130, precision: "minute", start_ms: Date.UTC(2025, 10, 30, 9), offset_min: 540, zone: "Asia/Seoul", venue: "KSPO Dome", city: "Seoul", origin: "job", label_basis: "authority", subjects,
      import_id: hex("import"), raw: { source_label: "Old job event list, line 182", rows: ['{"event_id": "evt_20251130_0412", "title_en": "MMA red carpet", "source": "<b>not markup</b>"}', '{"event_label": "251130 MMA red carpet arrivals"}'], truncated: false } });
    place(mma, ids.slice(0, 12), "confirmed", "operator");
    place(mma, ids.slice(12, 17), "by_date", "upload_date", true);
    place(mma, ids.slice(17, 24), "by_date", "upload_date", false);
    attach(mma, "link", "https://example.org/notice/mma-2025-red-carpet");
    attach(mma, "picture", "mma-screenshot", new Uint8Array([137, 80, 78, 71, 1, 2, 3, 4]));
    const yeouido = addEvent({ name: "Fan sign, Yeouido", kind: "fansign", earliest_day: 20251129, venue: "The Hyundai Seoul", subjects });
    place(yeouido, ids.slice(30, 36), "confirmed", "operator");
    addEvent({ name: "써머 #ODDYOUTH 공항", kind: "social_post", earliest_day: 20251121, origin: "job", label_basis: "caption", confirm_state: "unconfirmed", subjects, import_id: hex("import") });
    for (const day of [20250412, 20250406, 20250301]) addEvent({ event_id: hex(`cluster${day}`), name: "Pictures from fan accounts", kind: "pictures", earliest_day: day, origin: "job", label_basis: "unlabelled", folded: true, confirm_state: "unconfirmed", subjects, import_id: hex("import") });
    addEvent({ name: "ODD YOUTH 1st fan concert", kind: "concert", earliest_day: 20261129, precision: "minute", start_ms: Date.UTC(2026, 10, 29, 9), offset_min: 540, zone: "Asia/Seoul", venue: "Olympic Hall", city: "Seoul", origin: "vault", label_basis: "vault", confirm_state: "unconfirmed", vault_status: "confirmed", status_word: "Coming up", passed_unproven: true, subjects });
    addEvent({ name: "Fansign", kind: "fansign", earliest_day: 20241201, latest_day: 20241231, precision: "month", origin: "job", label_basis: "authority", confirm_state: "unconfirmed", subjects, import_id: hex("import") });
    cal.imports = [{ import_id: hex("import"), label: "task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8", events: 456, unconfirmed: 418, authority_unconfirmed: 144, state: "active" }];
    return { yes24, mma, yeouido };
  }

  const itemOf = (id: string) => base.items.find((item) => item.id === id);
  function counts(event: Ev) {
    const own = [...placements.entries()].filter(([key, p]) => key.startsWith(`${event.event_id}.`) && (p.state === "confirmed" || p.state === "by_date")).map(([key, p]) => ({ item: key.slice(65), p }));
    const shown = own.filter(({ item }) => !base.hidden.has(item));
    return {
      pictures: shown.filter(({ item }) => !isVideo(itemOf(item)!)).length, videos: shown.filter(({ item }) => isVideo(itemOf(item)!)).length, hidden: own.length - shown.length,
      by_date: own.filter(({ p }) => p.state === "by_date").length, by_date_named: own.filter(({ p }) => p.state === "by_date" && p.named).length,
      placed_by_you: own.filter(({ p }) => p.how === "operator").length,
      tiles: shown.slice(0, 4).map(({ item }) => ({ item_id: item, kind: isVideo(itemOf(item)!) ? "video" : "image", duration_ms: isVideo(itemOf(item)!) ? 42_000 : null })),
    };
  }
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  const dayText = (day: number) => `${day % 100} ${MONTHS[Math.floor(day / 100) % 100 - 1]} ${Math.floor(day / 10_000)}`;
  function rowOf(event: Ev, today: number) {
    const c = counts(event);
    return {
      event_id: event.event_id, name: event.name, other_names: event.other_names, kind: event.kind, day_text: event.precision === "month" ? `${MONTHS[Math.floor(event.earliest_day / 100) % 100 - 1]} ${Math.floor(event.earliest_day / 10_000)}` : dayText(event.earliest_day),
      earliest_day: event.earliest_day, latest_day: event.latest_day, precision: event.precision, start_ms: event.start_ms, offset_min: event.offset_min, zone: event.zone, venue: event.venue, city: event.city,
      can_confirm: event.can_confirm, timeline_state: event.timeline_state, evidence_url: event.evidence_url, career_phase: event.career_phase, published_on: event.published_on,
      confirm_state: event.confirm_state, origin: event.origin, label_basis: event.label_basis, folded: event.folded, vault_status: event.vault_status, status_word: event.status_word, passed_unproven: event.passed_unproven,
      subjects: event.subjects.map((id) => ({ subject_id: id, name: base.subjects.get(id)?.names[0]?.name ?? "(no longer listed)", listed: base.subjects.get(id)?.state === "active" })),
      pictures: c.pictures, videos: c.videos, hidden: c.hidden, by_date: c.by_date, by_date_named: c.by_date_named, placed_by_you: c.placed_by_you, tiles: c.tiles,
      attachments: [...attachments.values()].filter((a) => a.event_id === event.event_id && a.state === "active").length, upcoming: event.latest_day >= today, colour: null, colour_reason: null, rev: event.rev,
    };
  }
  function shown(input: Record<string, unknown>): Ev[] {
    const today = input.today as number;
    const subject = (input.subject_id as string | null) ?? null;
    const list = [...events.values()].filter((e) => e.state === "active" && (!subject || e.subjects.includes(subject)));
    const visible = input.show_all ? list : list.filter((e) => (e.confirm_state === "confirmed" && counts(e).pictures + counts(e).videos > 0) || e.latest_day >= today);
    const coming = visible.filter((e) => e.latest_day >= today).sort((a, b) => a.earliest_day - b.earliest_day || (a.event_id < b.event_id ? -1 : 1));
    const past = visible.filter((e) => e.latest_day < today).sort((a, b) => b.earliest_day - a.earliest_day || (a.event_id < b.event_id ? 1 : -1));
    const around = input.around_day as number | undefined;
    if (around && around < today) return past.filter((e) => e.earliest_day <= around);
    if (around) return [...coming.filter((e) => e.earliest_day >= around), ...past];
    return [...coming, ...past];
  }
  function startRun(kind: string, report: Record<string, unknown> | null, changes: Change[], operationId?: string | null) {
    cal.nextRunId += 1;
    const id = operationId ?? `cal-run-${cal.nextRunId}`;
    runChanges.set(id, changes);
    base.runs.set(id, { run_id: id, kind, reads: 0, runningReads: cal.runningReads, cancelled: false, total: 1, report: report ?? {}, changes: [], failWith: null, apply: () => { for (const change of changes) change.apply(); } });
    return id;
  }
  const field = <K extends keyof Ev>(event: Ev, key: K, value: Ev[K]): Change => {
    const before = event[key];
    return { apply: () => { event[key] = value; }, revert: () => { event[key] = before; } };
  };
  const placementChange = (key: string, next: Placement | undefined): Change => {
    const before = placements.get(key);
    return { apply: () => { if (next) placements.set(key, next); }, revert: () => { if (before) placements.set(key, before); else placements.delete(key); } };
  };

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    switch (command) {
      case "sourcebook.calendar.page": {
        const list = shown(input);
        const cursor = input.cursor as { event_id: string } | null | undefined;
        const start = cursor ? list.findIndex((e) => e.event_id === cursor.event_id) + 1 : 0;
        const limit = Number(input.limit ?? 50);
        const page = list.slice(start, start + limit);
        const last = page.at(-1);
        const today = input.today as number;
        const all = [...events.values()].filter((e) => e.state === "active");
        return {
          rows: page.map((e) => rowOf(e, today)),
          next: last && start + page.length < list.length ? { phase: last.latest_day >= today ? "coming" : "past", sort_day: last.earliest_day, event_id: last.event_id } : null,
          held_back: input.show_all ? { unconfirmed_job: 0, from_notes: 0, folded_clusters: 0, no_pictures: 0 } : {
            unconfirmed_job: all.filter((e) => e.origin === "job" && e.confirm_state === "unconfirmed" && e.latest_day < today).length + 410,
            from_notes: all.filter((e) => e.origin === "vault" && e.latest_day < today).length + 6, folded_clusters: all.filter((e) => e.folded).length, no_pictures: 1,
          },
          imports: cal.imports, notes: { folder_set: cal.notes.folder !== null, state: cal.notes.state, changed: false }, plan: "idx_sb_event_day", elapsed_ms: 2,
        };
      }
      case "sourcebook.calendar.strip": {
        const list = shown({ ...input, show_all: input.show_all });
        const years = [...new Set(list.map((e) => Math.floor(e.earliest_day / 10_000)))].sort((a, b) => b - a);
        return {
          years: years.map((year) => ({ year, months: Array.from({ length: 12 }, (_, at) => {
            const of = list.filter((e) => Math.floor(e.earliest_day / 100) === year * 100 + at + 1);
            const pictures = of.reduce((sum, e) => sum + counts(e).pictures, 0);
            return { month: at + 1, events: of.length, pictures, size: pictures === 0 ? 0 : pictures < 10 ? 1 : pictures < 100 ? 2 : 3, upcoming: of.some((e) => e.latest_day >= (input.today as number)), colour: null };
          }) })),
          more_years: false,
        };
      }
      case "sourcebook.calendar.event.get": {
        const event = events.get(input.event_id as string);
        if (!event) throw { code: "NOT_FOUND", message: "No such event." };
        const row = rowOf(event, TODAY);
        return {
          ...row, when: event.when, raw: event.raw, editable: event.origin !== "vault", import_id: event.import_id, merged_into: event.merged_into, state: event.state, field_edited_by_operator: event.field_edited_by_operator,
          attachments: [...attachments.values()].filter((a) => a.event_id === event.event_id).map(({ attachment_id, kind, link, scrape_id, type, size, state, added_at_ms }) => ({ attachment_id, kind, link, scrape_id, type, size, state, added_at_ms })),
        };
      }
      case "sourcebook.calendar.parse": {
        const key = `${input.line}\n${JSON.stringify(input.dropped_spans ?? [])}`;
        const answer = parseAnswers.get(key) ?? parseAnswers.get(`${input.line}\n*`);
        if (answer) return answer;
        return { tokens: [], who: [], what: { name: String(input.line), kind: "other" }, when: null, where: { venue: null, city: null }, problems: ["No date found. Add one, for example 14 dec."], can_save: false };
      }
      case "sourcebook.calendar.event.define": {
        const existing = input.event_id ? events.get(input.event_id as string) : undefined;
        if (existing && input.expected_rev !== undefined && input.expected_rev !== existing.rev) throw { code: "REV_CONFLICT", message: "The event changed elsewhere; reload it." };
        const w = input.when as { start: When; end: When | null };
        const day = Number(w.start.value.slice(0, 10).replace(/-/g, "").padEnd(8, "1"));
        if (existing) {
          const offset = /([+-])(\d{2}):(\d{2})$/.exec(w.start.value);
          const timed = /T\d{2}:\d{2}/.test(w.start.value);
          const dayChanged = w !== existing.when && JSON.stringify(w) !== JSON.stringify(existing.when);
          if (dayChanged) Object.assign(existing, { earliest_day: day, latest_day: w.end ? Number(w.end.value.slice(0, 10).replace(/-/g, "")) : day, start_ms: timed ? Date.parse(w.start.value) : null, offset_min: offset ? (offset[1] === "-" ? -1 : 1) * (Number(offset[2]) * 60 + Number(offset[3])) : existing.offset_min });
          Object.assign(existing, { name: input.name, other_names: input.other_names, kind: input.kind, when: w, zone: input.zone, venue: input.venue, city: input.city, subjects: input.subject_ids, rev: existing.rev + 1, field_edited_by_operator: true });
          return { event_id: existing.event_id, rev: existing.rev, created: false, sync_run_ids: [] };
        }
        const id = addEvent({ event_id: hex(`quick${events.size}${input.name}`), name: input.name as string, kind: input.kind as string, earliest_day: day, precision: w.start.precision, zone: input.zone as string | null, venue: input.venue as string | null, city: input.city as string | null, subjects: input.subject_ids as string[], when: w });
        return { event_id: id, rev: 1, created: true, sync_run_ids: [] };
      }
      case "sourcebook.calendar.event.confirm": {
        const confirmed = input.confirmed === true;
        if (typeof input.import_id === "string") {
          const targets = [...events.values()].filter((e) => e.import_id === input.import_id && e.label_basis === "authority" && e.confirm_state === "unconfirmed");
          const changes = targets.map((e) => field(e, "confirm_state", confirmed ? "confirmed" : "unconfirmed"));
          for (const change of changes) change.apply();
          cal.imports = cal.imports.map((line) => ({ ...line, authority_unconfirmed: 0 }));
          const runId = startRun("calendar_bulk", { changed: targets.length }, []);
          runChanges.set(runId, changes);
          // As voxvulgi_calendar_io confirm(): the import_id path answers changed null; the count is the run's report (D2).
          return { changed: null, unchanged: null, run_id: runId, sync_run_ids: [] };
        }
        let changed = 0;
        for (const id of input.event_ids as string[]) {
          const event = events.get(id)!;
          const next = confirmed ? "confirmed" : "unconfirmed";
          if (event.confirm_state !== next) { event.confirm_state = next; changed += 1; }
        }
        return { changed, unchanged: (input.event_ids as string[]).length - changed, run_id: null, sync_run_ids: [] };
      }
      case "sourcebook.calendar.event.retire": {
        const event = events.get(input.event_id as string)!;
        const into = input.into_event_id ? events.get(input.into_event_id as string)! : null;
        const changes = [field(event, "state", into ? "merged" : "deleted"), field(event, "merged_into", into?.event_id ?? null)];
        return { run_id: startRun("event_retire", { changes: 2 }, changes, operationId) };
      }
      case "sourcebook.calendar.placement.set": {
        const eventId = input.event_id as string;
        const event = events.get(eventId)!;
        const changes: Change[] = [];
        let eventConfirmed = false;
        if (input.confirm_event && event.confirm_state === "unconfirmed") { changes.push(field(event, "confirm_state", "confirmed")); eventConfirmed = true; }
        let items = (input.item_ids as string[] | undefined) ?? [];
        if (input.book_day) items = cal.unplaced.pages.get(`${(input.book_day as { day: number }).day}.${(input.book_day as { basis: string }).basis}`) ?? [];
        if (input.batch_day) items = [...base.captures.values()].filter((c) => c.claim_day === (input.batch_day as { day: number }).day && c.lane === (input.batch_day as { lane: string }).lane && !c.hidden).map((c) => c.item_id);
        if (input.action === "confirm_named") items = [...placements.entries()].filter(([key, p]) => key.startsWith(`${eventId}.`) && p.state === "by_date" && p.named).map(([key]) => key.slice(65));
        const next = (key: string): Placement => {
          const current = placements.get(key);
          if (input.action === "reject") return { state: "rejected", how: current?.how ?? "upload_date", named: current?.named ?? false };
          if (input.action === "remove") return { state: "withdrawn", how: current?.how ?? "operator", named: false };
          if (input.action === "place") return { state: "confirmed", how: "operator", named: false };
          return { state: "confirmed", how: current?.how ?? "upload_date", named: current?.named ?? false };
        };
        for (const item of items) changes.push(placementChange(`${eventId}.${item}`, next(`${eventId}.${item}`)));
        for (const change of changes) change.apply();
        const runId = input.action === "place" || input.action === "confirm_named" || items.length > 1 ? startRun("placement_set", null, []) : null;
        if (runId) runChanges.set(runId, changes);
        return { changed: items.length, unchanged: 0, event_confirmed: eventConfirmed, run_id: runId };
      }
      case "sourcebook.calendar.sync": return { run_id: startRun("placement_sync", { added: 3, withdrawn: 1, unchanged: 20, items_dated: 24, items_undated: 96, chunks: 1, max_hold_ms: 12 }, [], operationId), joined: false };
      case "sourcebook.calendar.unplaced.days": return { groups: cal.unplaced.groups, over_limit: cal.unplaced.over_limit };
      case "sourcebook.calendar.unplaced.page": {
        const ids = cal.unplaced.pages.get(`${input.day}.${input.basis}`) ?? [];
        const start = typeof input.cursor === "number" ? input.cursor : 0;
        const limit = Number(input.limit ?? 48);
        return { rows: ids.slice(start, start + limit).map((id) => { const item = itemOf(id)!; return { ...item, sb_full: false, kind: isVideo(item) ? "video" : "image" }; }), next: start + limit < ids.length ? start + limit : null };
      }
      case "sourcebook.calendar.nearest": {
        const days: Record<string, unknown[]> = {};
        for (const day of input.days as number[]) if (cal.nearestDays[String(day)]) days[String(day)] = cal.nearestDays[String(day)];
        return { days };
      }
      case "sourcebook.calendar.import.preview": return { run_id: startRun("calendar_import_preview", { report: cal.importReport }, [], operationId) };
      case "sourcebook.calendar.import.start": {
        if (cal.importStartFailure) throw cal.importStartFailure;
        const runId = startRun("calendar_import", { written: { events: 456, origins: 456, subject_links: 456 }, unchanged: 0, changed_kept_edits: 0, chunks: 10, max_hold_ms: 90 }, [], operationId);
        return { run_id: runId, import_id: hex("import") };
      }
      case "sourcebook.calendar.import.retire": {
        const targets = [...events.values()].filter((e) => e.import_id === input.import_id && e.confirm_state === "unconfirmed" && !e.field_edited_by_operator);
        return { run_id: startRun("import_retire", { changes: targets.length }, targets.map((e) => field(e, "state", input.active ? "active" : "deleted")), operationId) };
      }
      case "sourcebook.calendar.attach_batch.preview": return cal.attachPreview;
      case "sourcebook.calendar.attach_batch.start": return { run_id: startRun("attach_batch", { placed: 1204, unchanged: 0, chunks: 7, max_hold_ms: 80 }, [], operationId) };
      case "sourcebook.calendar.notes.status": return notesStatus();
      case "sourcebook.calendar.notes.set": {
        if (cal.notesSetRefusal) return { ...notesStatus(), folder: input.folder, state: "refused", reason: cal.notesSetRefusal };
        cal.notes.folder = (input.folder as string | null) ?? null;
        cal.notes.state = cal.notes.folder ? "ok" : "not_set";
        if (cal.notes.folder) Object.assign(cal.notes, { events: 5, planned: 2, read_at_ms: NOW - 8 * 60_000 });
        return notesStatus();
      }
      case "sourcebook.calendar.notes.refresh": return cal.notes.folder ? { run_id: startRun("vault_refresh", { rows: 0 }, [], operationId), unchanged: false } : { run_id: null, unchanged: true };
      case "sourcebook.calendar.notes.match": {
        cal.notes.unmatched = cal.notes.unmatched.filter((entry) => entry.vault_id !== input.vault_id);
        return { changed: true, events_updated: 2 };
      }
      case "sourcebook.calendar.attachment.part": {
        const bytes = Uint8Array.from(atob(input.data_base64 as string), (char) => char.charCodeAt(0));
        if (bytes.length > 65_536) throw { code: "TOO_LARGE", message: "A part holds at most 65,536 bytes." };
        const list = parts.get(input.upload_id as string) ?? [];
        if (input.index !== list.length) throw { code: "INVALID_INPUT", message: "Parts arrive in order." };
        list.push(bytes);
        parts.set(input.upload_id as string, list);
        return { received_bytes: list.reduce((sum, part) => sum + part.length, 0) };
      }
      case "sourcebook.calendar.attachment.add": {
        const eventId = input.event_id as string;
        if (typeof input.link === "string") return { ...answerOf(attach(eventId, "link", input.link)), reused_file: false };
        const list = parts.get(input.upload_id as string) ?? [];
        const bytes = new Uint8Array(list.reduce((sum, part) => sum + part.length, 0));
        let at = 0;
        for (const part of list) { bytes.set(part, at); at += part.length; }
        if (bytes.length !== input.size) throw { code: "INVALID_INPUT", message: "The picture's size does not match." };
        return { ...answerOf(attach(eventId, "picture", input.sha256 as string, bytes)), reused_file: false };
      }
      case "sourcebook.calendar.attachment.set": {
        const entry = attachments.get(input.attachment_id as string)!;
        const changed = entry.state !== input.state;
        entry.state = input.state as string;
        return { changed };
      }
      case "sourcebook.calendar.attachment.read": {
        const entry = attachments.get(input.attachment_id as string)!;
        const bytes = entry.bytes ?? new Uint8Array();
        const offset = Number(input.offset);
        const slice = bytes.subarray(offset, offset + Number(input.length));
        return { data_base64: btoa(String.fromCharCode(...slice)), size: bytes.length, type: entry.type ?? "png", eof: offset + slice.length >= bytes.length };
      }
      case "sourcebook.calendar.undo": {
        const changes = runChanges.get(input.run_id as string) ?? [];
        for (const change of [...changes].reverse()) change.revert();
        return { written: changes.length, skipped_changed_since: 0 };
      }
      case "sourcebook.gallery.page":
      case "sourcebook.gallery.count": {
        if (input.event_id || input.from_day || input.place) {
          const matching = [...events.values()].filter((e) => e.state === "active" && (!input.event_id || e.event_id === input.event_id)
            && (!input.from_day || (e.earliest_day <= (input.to_day as number) && e.latest_day >= (input.from_day as number)))
            && (!input.place || `${e.venue ?? ""} ${e.city ?? ""}`.toLowerCase().includes(String(input.place).toLowerCase())));
          const ids = [...new Set(matching.flatMap((e) => [...placements.entries()].filter(([key, p]) => key.startsWith(`${e.event_id}.`) && (p.state === "confirmed" || p.state === "by_date")).map(([key]) => key.slice(65))))]
            .filter((id) => !base.hidden.has(id)).sort();
          if (command === "sourcebook.gallery.count") return { total: ids.length, exact: true, elapsed_ms: 1 };
          const cursor = input.cursor as { item_id: string } | null;
          const start = cursor ? ids.indexOf(cursor.item_id) + 1 : 0;
          const page = ids.slice(start, start + Math.min(Number(input.limit), 30));
          const retired = input.event_id && events.get(input.event_id as string)?.state !== "active";
          return {
            rows: page.map((id) => { const item = itemOf(id)!; return { ...item, sb_full: false, kind: isVideo(item) ? "video" : "image", sb_event: markOf(id) }; }),
            next_cursor: start + page.length < ids.length && page.length ? { created_at_ms: itemOf(page.at(-1)!)!.created_at_ms, item_id: page.at(-1) } : null,
            plan: "event_items", chunks: 1, scanned: page.length, elapsed_ms: 1, ...(retired ? { filter_label: "(no longer listed)" } : {}),
          };
        }
        const answer = base.handle(command, input, operationId) as { rows?: Array<Record<string, unknown>> };
        if (command === "sourcebook.gallery.page" && Array.isArray(answer.rows)) return { ...answer, rows: answer.rows.map((row) => ({ ...row, sb_event: markOf(row.id as string) })) };
        return answer;
      }
      case "sourcebook.item.get": {
        const answer = base.handle(command, input, operationId) as Record<string, unknown>;
        const own = [...placements.entries()].filter(([key, p]) => key.endsWith(`.${input.item_id}`) && (p.state === "confirmed" || p.state === "by_date")).slice(0, 4);
        if (!own.length) return answer;
        return {
          ...answer,
          events: own.map(([key, p]) => {
            const event = events.get(key.slice(0, 64))!;
            return { event_id: event.event_id, name: event.name, kind: event.kind, day_text: `Sun ${dayText(event.earliest_day)}`, earliest_day: event.earliest_day, time_text: event.start_ms ? "Seoul 18:00 (10:00 your time)" : null, venue: event.venue, city: event.city,
              state: p.state, how: p.how, basis_text: p.state === "by_date" ? "uploaded 1 Dec 2025, the day after this event" : null };
          }),
        };
      }
      default: return base.handle(command, input, operationId);
    }
  }
  function markOf(itemId: string) {
    const entry = [...placements.entries()].find(([key, p]) => key.endsWith(`.${itemId}`) && (p.state === "confirmed" || p.state === "by_date"));
    if (!entry) return null;
    const event = events.get(entry[0].slice(0, 64))!;
    return { event_id: event.event_id, name: event.name, day_text: dayText(event.earliest_day), city: event.city, state: entry[1].state };
  }
  function answerOf(id: string) {
    const entry = attachments.get(id)!;
    return { attachment_id: id, kind: entry.kind, scrape_id: entry.scrape_id, type: entry.type, size: entry.size };
  }
  function notesStatus() {
    const n = cal.notes;
    return {
      folder: n.folder, state: n.state, reason: n.reason,
      files: n.folder ? { event_log: { size: 15_546, modified_ms: NOW - 3_600_000, lines: 5, unreadable: 0 }, planned_log: { size: 12_408, modified_ms: NOW - 3_600_000, lines: 4, unreadable: 0 } } : null,
      events: n.events, planned: n.planned, not_dated: n.not_dated, gone: n.gone, unmatched: n.unmatched, read_at_ms: n.read_at_ms,
    };
  }

  return {
    ...base,
    handle,
    events, placements, attachments, parts, runChanges, parseAnswers, cal, seedCalendar, addEvent, place, attach,
    reset() {
      base.reset();
      events.clear(); placements.clear(); attachments.clear(); parts.clear(); runChanges.clear(); parseAnswers.clear();
      Object.assign(cal, {
        imports: [], unplaced: { groups: [], over_limit: false, pages: new Map() }, nearestDays: {}, attachPreview: null, importReport: null, runningReads: 0, notesSetRefusal: null, importStartFailure: null, nextRunId: 0,
        notes: { folder: null, state: "not_set", reason: null, events: 0, planned: 0, not_dated: 0, gone: 0, unmatched: [], read_at_ms: null },
      });
    },
  };
}

export type CalendarFake = ReturnType<typeof createCalendarFake>;

/** The import report of decision real-data's numbers (job 0007), as the run status answers it. */
export function importReport(subject: { subject_id: string | null; name: string | null } = { subject_id: null, name: null }) {
  return {
    report_hash: "c4".repeat(32),
    job: { label: "task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8", task_id: "task_cwb_isrc_0007_01k9z8y7x6w5v4t3s2r1q0p9n8", folder_read: "D:\\Old\\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8" },
    files: [
      { name: "assistant_workspace/notes/event_registry.jsonl", rows: 456, unreadable_lines: 0, sha256: "2e3e0b00f37e47d0".padEnd(64, "0") },
      { name: "logs/task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8.public_event_index.jsonl", rows: 43, unreadable_lines: 0, sha256: "7c1a9e52b04d33f8".padEnd(64, "0") },
    ],
    registry: { rows: 456, authority: 182, caption: 184, unlabelled: 90, day: 453, month: 3, first_day: 20070923, last_day: 20260608, new: 456, unchanged: 0, changed: 0 },
    index: { rows: 43, folded_by_date: 39, folded_by_label: 2, kept_not_events: 2 },
    subject,
    samples: { unreadable: [], kept_not_events: ["fansite account inventory (index line 41)", "Chinese fan archive lane (index line 43)"] },
    elapsed_ms: 820,
  };
}
