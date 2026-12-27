import { TODAY, createCalendarFake } from "./wp0362FakeCalendar.ts";

/**
 * WP-0363 MT-05 test support (not a test file): the WP-0362 stateful fake extended with the colour answers of interface.commands
 * of governance/workflow/work_packets/WP-0363_SOURCEBOOK_COLOURS_v1.json: sourcebook.calendar.page (rows gain colour,
 * colour_reason and depth; the answer gains depth_run_id), .strip (months gain colour and out_of_reach), .event.get, the new reads
 * sourcebook.depth.event, .sources and .out_of_reach, the run sourcebook.depth.check with its sourcebook.run.status, and
 * sourcebook.source.link taking an old job's X accounts. Answers carry exactly the fields interface.commands names. Row tiles
 * carry the backend's kind word `picture` (decision picture-tiles). Earlier fakes do not know these commands: their reads fail.
 */
export type DepthLabel = "no_source" | "before_start" | "not_started" | "partly" | "dug";
export type Colour = "green" | "amber" | "grey";
export type DepthShape = {
  label: DepthLabel; n: number; m: number; out_of_reach: number; since_day: number | null; a: number | null; b: number | null; as_of_day: number | null; action: null; waiting: null;
};
export type Cell = { colour: Colour; colour_reason: string; depth: DepthShape };
export type SourceCell = {
  source_key: string; service: string; label: string; profile_link: string; group: "reachable" | "out_of_reach"; state: "covered" | "starts_after" | "open" | null;
  reason: string; a: number | null; b: number | null; via_group: boolean;
};
export type Walk = {
  end: string; qualifies: boolean; reason: string; a: number | null; b: number | null; read_day: number | null; start_day: number | null; start_proven: boolean;
  later_reason: string | null; later_a: number | null; listed: number; downloaded: number; missing_dated: number; missing_undated: number; missing_unseen: number;
  undated: number; vanished: number; operator_deleted: number; stories: number; subscriptions: number; measured_at_ms: number;
};

const COLOUR_OF: Record<DepthLabel, Colour> = { dug: "green", partly: "amber", not_started: "grey", no_source: "grey", before_start: "grey" };
const READABLE = ["youtube", "instagram", "tiktok", "image"];

/** A depth object with every field of interface.commands (action and waiting null). */
export function depthOf(label: DepthLabel, values: Partial<Omit<DepthShape, "label" | "action" | "waiting">> = {}): DepthShape {
  return { label, n: 0, m: 0, out_of_reach: 0, since_day: null, a: null, b: null, as_of_day: 20261207, ...values, action: null, waiting: null };
}
/** A cell: the label's colour, the reason code and the depth. */
export const cellOf = (label: DepthLabel, reason: string, values: Partial<Omit<DepthShape, "label" | "action" | "waiting">> = {}): Cell =>
  ({ colour: COLOUR_OF[label], colour_reason: reason, depth: depthOf(label, values) });
/** A walk with every field of sourcebook.depth.sources. */
export function walkOf(values: Partial<Walk> = {}): Walk {
  return {
    end: "true_end", qualifies: true, reason: "read_past", a: null, b: null, read_day: 20261130, start_day: null, start_proven: false, later_reason: null, later_a: null,
    listed: 100, downloaded: 100, missing_dated: 0, missing_undated: 0, missing_unseen: 0, undated: 0, vanished: 0, operator_deleted: 0, stories: 0, subscriptions: 1,
    measured_at_ms: Date.UTC(2026, 11, 7, 13, 5), ...values,
  };
}
const colourReport = () => ({
  passes: 1, subjects: 1, sources: 2, subscriptions: 2, members_read: 10, receipts_read: 2, events: 4, cells_written: 4, cells_unchanged: 0, walks_written: 2, green: 1, amber: 1,
  grey: 2, chunks: 1, busy_waits: 0, max_hold_ms: 4, store_requests: 12, evidence_ms: 3, read_ms: 2, elapsed_ms: 9, put_back: 0, cancelled: false,
});

export function createDepthFake(count = 120) {
  const base = createCalendarFake(count);
  const depth = {
    /** event_id -> its cell; events without one answer three nulls. */
    cells: new Map<string, Cell>(),
    /** depth_run_id of the next page answers, one each (null after). */
    pageRunIds: [] as string[],
    /** "YYYY-MM" -> the month's colour and ring on the strip. */
    strip: new Map<string, { colour: Colour; out_of_reach: boolean }>(),
    /** sourcebook.depth.event: the event's known sources, more_sources and as_of_ms. */
    eventSources: new Map<string, SourceCell[]>(),
    moreSources: new Map<string, number>(),
    asOfMs: Date.UTC(2026, 11, 7, 13, 5),
    eventRunIds: [] as string[],
    /** sourcebook.depth.sources: walks by source key (none: never measured) and the sources a person's groups bring. */
    walks: new Map<string, Walk>(),
    groupSources: new Map<string, Array<{ source_key: string; service: string; label: string; profile_link: string; group_subject_id: string }>>(),
    sourcesRunIds: [] as string[],
    /** Reads that fail (as in Safe Mode or an unreadable store). */
    failing: new Set<string>(),
    sourceCounts: new Map<string, number>(),
    checkFailure: null as { code: string; message: string } | null,
    runs: new Map<string, { reads: number; runningReads: number; onEnd: (() => void) | null }>(),
    runningReads: 1,
    nextRun: 0,
  };

  const cellFields = (eventId: string, upcoming: boolean) => {
    const cell = upcoming ? undefined : depth.cells.get(eventId);
    return { source_count: depth.sourceCounts.get(eventId) ?? 0, ...(cell ? { colour: cell.colour, colour_reason: cell.colour_reason, depth: cell.depth } : { colour: null, colour_reason: null, depth: null }) };
  };
  const linkedKeys = (subjectId: string) => [...base.links.entries()].filter(([key, on]) => on && key.startsWith(`${subjectId}.`)).map(([key]) => key.split(".")[1]);
  /** A colour run the window follows: running for `runningReads` reads, then done (onEnd once). */
  function colourRun(runId: string, onEnd: (() => void) | null = null) {
    depth.runs.set(runId, { reads: 0, runningReads: depth.runningReads, onEnd });
    return runId;
  }

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    if (depth.failing.has(command)) throw { code: "STORE_UNAVAILABLE", message: "The store did not answer." };
    switch (command) {
      case "sourcebook.calendar.page": {
        const answer = base.handle(command, input, operationId) as { rows: Array<Record<string, unknown>> } & Record<string, unknown>;
        return {
          ...answer,
          rows: answer.rows.map((row) => ({
            ...row, ...cellFields(row.event_id as string, row.upcoming as boolean),
            tiles: (row.tiles as Array<Record<string, unknown>>).map((tile) => ({ ...tile, kind: tile.kind === "image" ? "picture" : tile.kind })),
          })),
          depth_run_id: depth.pageRunIds.shift() ?? null,
        };
      }
      case "sourcebook.calendar.strip": {
        const answer = base.handle(command, input, operationId) as { years: Array<{ year: number; months: Array<Record<string, unknown>> }>; more_years: boolean };
        return {
          ...answer,
          years: answer.years.map((entry) => ({
            ...entry,
            months: entry.months.map((month) => {
              const value = (month.events as number) > 0 ? depth.strip.get(`${entry.year}-${String(month.month).padStart(2, "0")}`) : undefined;
              return { ...month, colour: value?.colour ?? null, out_of_reach: value?.out_of_reach ?? false };
            }),
          })),
        };
      }
      case "sourcebook.calendar.event.get": {
        const answer = base.handle(command, input, operationId) as Record<string, unknown>;
        return { ...answer, ...cellFields(answer.event_id as string, answer.upcoming as boolean) };
      }
      case "sourcebook.depth.event": {
        const eventId = input.event_id as string;
        const event = base.events.get(eventId);
        if (!event) throw { code: "NOT_FOUND", message: "No such event." };
        const upcoming = event.latest_day >= ((input.today as number | undefined) ?? TODAY);
        const fields = cellFields(eventId, upcoming);
        return {
          event_id: eventId, upcoming, ...fields, as_of_ms: fields.depth ? depth.asOfMs : null,
          sources: fields.depth ? depth.eventSources.get(eventId) ?? [] : [], more_sources: depth.moreSources.get(eventId) ?? 0, run_id: depth.eventRunIds.shift() ?? null,
        };
      }
      case "sourcebook.depth.sources": {
        const subjectId = input.subject_id as string;
        const own = linkedKeys(subjectId).map((key) => base.sources.get(key)!).map((source) => {
          const reachable = READABLE.includes(source.service);
          return {
            source_key: source.source_key, service: source.service, label: source.label, profile_link: source.profile_link, group: reachable ? "reachable" : "out_of_reach",
            via: "own", group_subject_id: null, found: reachable && source.subscriptions.length > 0, walk: reachable ? depth.walks.get(source.source_key) ?? null : null,
          };
        });
        const fromGroups = (depth.groupSources.get(subjectId) ?? []).map((source) => ({
          source_key: source.source_key, service: source.service, label: source.label, profile_link: source.profile_link, group: "reachable", via: "group",
          group_subject_id: source.group_subject_id, found: true, walk: depth.walks.get(source.source_key) ?? null,
        }));
        const sources = [...own, ...fromGroups];
        return {
          subject_id: subjectId, sources,
          counts: { reachable: sources.filter((s) => s.group === "reachable").length, out_of_reach: sources.filter((s) => s.group === "out_of_reach").length, read_to_end: sources.filter((s) => s.walk?.qualifies).length },
          run_id: depth.sourcesRunIds.shift() ?? null, elapsed_ms: 1,
        };
      }
      case "sourcebook.depth.out_of_reach": {
        const subjectId = (input.subject_id as string | null) ?? null;
        const query = typeof input.query === "string" ? input.query.toLowerCase() : "";
        const all = [...base.sources.values()].filter((source) => !READABLE.includes(source.service))
          .sort((a, b) => (a.label < b.label ? -1 : a.label > b.label ? 1 : a.profile_link < b.profile_link ? -1 : 1))
          .map((source) => {
            const linkedTo = [...base.links.entries()].filter(([key, on]) => on && key.endsWith(`.${source.source_key}`)).length;
            return { source_key: source.source_key, service: source.service, profile_link: source.profile_link, label: source.label, linked: subjectId !== null && base.links.get(`${subjectId}.${source.source_key}`) === true, linked_to: linkedTo };
          });
        const sources = all.filter((source) => !query || source.label.toLowerCase().includes(query) || source.profile_link.toLowerCase().includes(query));
        return { sources, total: sources.length, linked_total: sources.filter((source) => source.linked_to > 0).length, elapsed_ms: 1 };
      }
      case "sourcebook.depth.check": {
        if (!operationId) throw new Error("runs need an operation id");
        if (depth.checkFailure) throw depth.checkFailure;
        return { run_id: colourRun(operationId), joined: false };
      }
      case "sourcebook.run.status": {
        const run = depth.runs.get(input.run_id as string);
        if (!run) return base.handle(command, input, operationId);
        run.reads += 1;
        const head = { run_id: input.run_id, kind: "colour", started_at_ms: 1, phase: "cells" };
        if (run.reads <= run.runningReads) return { ...head, state: "running", progress: { phase: "cells", done: 1, total: 4 }, ended_at_ms: null, report: null, error: null };
        if (run.onEnd) { run.onEnd(); run.onEnd = null; }
        return { ...head, state: "done", progress: { phase: "cells", done: 4, total: 4 }, ended_at_ms: 2, report: colourReport(), error: null };
      }
      default: return base.handle(command, input, operationId);
    }
  }

  return {
    ...base,
    handle,
    depth,
    colourRun,
    /** An account an old job named: a source of service X with no subscription (state out_of_reach). */
    account(handle: string) { return base.source("x", `x:${handle}`, handle, [], 0); },
    reset() {
      base.reset();
      depth.sourceCounts.clear(); depth.cells.clear(); depth.strip.clear(); depth.eventSources.clear(); depth.moreSources.clear(); depth.walks.clear(); depth.groupSources.clear(); depth.failing.clear(); depth.runs.clear();
      depth.pageRunIds.length = 0; depth.eventRunIds.length = 0; depth.sourcesRunIds.length = 0;
      depth.checkFailure = null; depth.runningReads = 1; depth.nextRun = 0; depth.asOfMs = Date.UTC(2026, 11, 7, 13, 5);
    },
  };
}

export type DepthFake = ReturnType<typeof createDepthFake>;
