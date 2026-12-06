import { createSubjectsFake } from "./wp0361FakeSubjects.ts";

/**
 * WP-0365 MT-05 test support (not a test file): the WP-0361 stateful fake extended with the five bring-in commands of
 * interface.commands of governance/workflow/work_packets/WP-0365_SOURCEBOOK_JOB0007_STILLS_v1.json (with VV-0365-TD-048's
 * additions), their runs through sourcebook.run.status and .run.cancel, and item.get's brought_in. Answers carry only the
 * fields the interface names. The example numbers are the mock-up's (job 0007's folder counts; the rest invented).
 */
export const LABEL = "task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8";
export const JOB_ROOT = `D:\\Projects\\Image_sourcing\\lora_avatar_test_0007\\${LABEL}`;
export const BATCH = "a1".repeat(32);
export const OTHER_BATCH = "b2".repeat(32);
type Lane = "kept" | "rejects" | "small";
type Capture = { item_id: string; scrape_id: string; lane: Lane; lanes: Lane[]; claim_day: number; claim_day_basis: string | null; hidden: boolean; claims: unknown[]; claims_dropped: number };
type Run = { run_id: string; kind: "adopt_preview" | "adopt"; reads: number; cancelled: boolean; input: Record<string, unknown> };

const accounts = Array.from({ length: 21 }, (_, index) => ({ handle: `fansite_${String.fromCharCode(97 + index)}`, kind: "fansite" }));

/** The job 0007 shape of the mock-up's report: one disk, 2 files no list names, 1,240 library pictures without a scrape id. */
export function sampleReport(variant: "same" | "other" | "rerun" | "listed" = "same") {
  const other = variant === "other";
  const rerun = variant === "rerun";
  return {
    report_hash: "f0".repeat(32),
    listing_digest: "e1".repeat(32),
    job: { label: LABEL, task_id: LABEL.toLowerCase(), format: "scrape job lists v1", folder_read: JOB_ROOT, used_child: false },
    same_disk: !other,
    data_folder_disk: other ? "C:\\" : "D:",
    folders: [
      { lane: "kept", folder: "intake/accepted", files: 4105, pictures: 4105, bytes: 2_776_000_000, not_pictures: 0, subfolders_not_read: 1 },
      { lane: "rejects", folder: "intake/accepted/operator_rejects", files: 544, pictures: 543, bytes: 540_000_000, not_pictures: 1, subfolders_not_read: 0 },
      { lane: "small", folder: "intake/supplemental_sub1080_unique_images", files: 656, pictures: 655, bytes: 205_000_000, not_pictures: 1, subfolders_not_read: 3 },
    ],
    lists: { media_items: { rows: 5302, unreadable_lines: 0, sha256: "11".repeat(32) }, sub1080: { rows: 655, unreadable_lines: [97], sha256: "22".repeat(32) }, roster: { accounts: 21 } },
    pictures: {
      total: 5303, distinct: 5303, listed_equal: 5298, listed_other_hash: 3, not_listed: variant === "listed" ? 0 : 2, same_picture_twice: 0,
      known: rerun ? 5303 : 0, removed_before: 0, in_store: rerun ? 5303 : 0, to_register: rerun ? 0 : 5301, rejects_hidden: rerun ? 0 : 543, small: 655,
    },
    to_register_by_lane: rerun ? { kept: 0, rejects: 0, small: 0 } : { kept: 4104, rejects: 543, small: 654 },
    changed_since_brought_in: 0,
    listed_missing: { kept: 1, rejects: 0, small: 1 },
    dates: { event_date: 655, event_date_token: 0, label: 12, event_id: 1402, seed: 2404, file_name: 188, undated: 640 },
    bytes: { total: 3_521_000_000, to_link: other ? 0 : 3_521_000_000, to_copy: other ? 3_521_000_000 : 0 },
    estimate_ms: (rerun ? 0 : 5301) * 1200,
    library_pictures_without_scrape_id: 1240,
    // Decision mt05-points (3) as MT-02 answers it: every sample {name, line, list, lane}.
    samples: {
      listed_other_hash: [
        { name: `${LABEL}.b0001.i0000412.s3a91c0de.jpg`, line: 412, list: "media_items", lane: "kept" },
        { name: `${LABEL}.b0001.i0001877.s0be22f14.jpg`, line: 1877, list: "media_items", lane: "kept" },
        { name: `${LABEL}.b0003.i0004410.s9d0e7a21.webp`, line: 4410, list: "media_items", lane: "rejects" },
      ],
      not_listed: variant === "listed" ? [] : [{ name: "IMG_0042.jpg", line: null, list: null, lane: "kept" }, { name: "screenshot_0117.png", line: null, list: null, lane: "small" }],
      listed_missing: [
        { name: `${LABEL}.b0002.i0002301.s51f0aa9c.jpg`, line: 2301, list: "media_items", lane: "kept" },
        { name: "sub1080_0311.webp", line: 311, list: "sub1080", lane: "small" },
      ],
      not_pictures: [{ name: ".gitkeep", line: null, list: null, lane: "rejects" }, { name: ".gitkeep", line: null, list: null, lane: "small" }],
    },
    accounts,
    elapsed_ms: 41_200,
  };
}

/** Old list rows of decision claims (source facts nested under `source`). */
export const CLAIMS = [
  {
    ledger: "media_items", line: 1204, item_id: "mi_1204", canonical_filename: `${LABEL}.b0001.i0001204.s3f9a0c7e.jpg`, original_filename: "01_seed_kpopping_260404_music_core_daily_fanmeeting.jpg",
    current_lane: "accepted", review_status: "accepted", width: 1080, height: 1350, short_side: 1080, sha256: "3f".repeat(32), accepted_at: "2026-05-24T16:30:21Z",
    source: { direct_url: "https://example.org/media/Gx1a2b3c4d.jpg?name=orig", source_status_url: "https://example.org/fansite_g/status/1910000000000000001", source_page_title: "260404 MUSIC CORE daily fan meeting", source_family: "kpopping", source_account: "@fansite_g", seed_id: "01_seed_kpopping_260404" },
  },
  { ledger: "sub1080", line: 88, sub1080_item_id: "s_88", source: { source_url: "https://example.org/gallery/260404-music-core", event_label: "Music Core 260404", source_family: "fansite gallery" } },
];

export function createAdoptFake(count = 120) {
  const base = createSubjectsFake(count);
  const captures = new Map<string, Capture>();
  const runs = new Map<string, Run>();
  const adopt = {
    variant: "same" as "same" | "other" | "rerun" | "listed",
    previewFailure: null as { code: string; message: string } | null,
    startFailure: null as { code: string; message: string } | null,
    runningReads: 1,
    /** At most this many rows per sourcebook.adopt.page answer (the backend takes up to 400). */
    pageCap: 400,
    batches: [] as Array<Record<string, unknown>>,
    /** book_subject_id on each batches entry (the bring-in's book subject; D4); a start with a book subject sets it. */
    bookSubjectId: null as string | null,
    previewInputs: [] as Array<Record<string, unknown>>,
    startInputs: [] as Array<{ input: Record<string, unknown>; operationId: string | null }>,
  };
  let previewSeq = 0;

  /** Seeds one batch: 40 kept (12 on 4 Apr, 8 on 3 Apr, 10 on 29 Mar, 10 with no date), 10 rejects (hidden), 10 small. */
  function seedBatch(state: "running" | "stopped" | "done" = "done", runId: string | null = null, batchId = BATCH, label = LABEL) {
    const plan: Array<[Lane, number, number, string | null]> = [
      ["kept", 12, 20260404, "seed"], ["kept", 8, 20260403, "event_date"], ["kept", 10, 20260329, "event_id"], ["kept", 10, 0, null],
      ["rejects", 5, 20260404, "label"], ["rejects", 5, 0, null], ["small", 10, 20260403, "file_name"],
    ];
    let at = batchId === BATCH ? 0 : 60;
    for (const [lane, n, day, basis] of plan) {
      for (let index = 0; index < n; index += 1, at += 1) {
        const id = base.items[at].id;
        captures.set(`${batchId}.${id}`, {
          item_id: id, scrape_id: (at.toString(16).padStart(2, "0")).repeat(32), lane, lanes: [lane], claim_day: day, claim_day_basis: basis,
          hidden: lane === "rejects", claims: at === 0 ? CLAIMS : [CLAIMS[0]], claims_dropped: 0,
        });
        if (lane === "rejects") base.hidden.add(id);
      }
    }
    adopt.batches = [...adopt.batches.filter((batch) => batch.batch_id !== batchId), batchAnswer(batchId, label, state, runId)];
  }

  function laneCount(batchId: string, lane: Lane) {
    return [...captures.entries()].filter(([key, capture]) => key.startsWith(`${batchId}.`) && capture.lane === lane).length;
  }
  function batchAnswer(batchId: string, label: string, state: string, runId: string | null) {
    const ofBatch = [...captures.entries()].filter(([key]) => key.startsWith(`${batchId}.`)).map(([, capture]) => capture);
    return {
      batch_id: batchId, label, format: "scrape job lists v1", root_display: batchId === BATCH ? JOB_ROOT : `D:\\Old\\${label}`, state, run_id: runId,
      counts: { kept: ofBatch.filter((c) => c.lane === "kept").length, rejects_hidden: ofBatch.filter((c) => c.lane === "rejects").length, small: ofBatch.filter((c) => c.lane === "small").length, known_before: 0, total: ofBatch.length },
      accounts, started_at_ms: batchId === BATCH ? 2_000 : 1_000, finished_at_ms: state === "done" ? 3_000 : null, failed: 0, planned: 5303,
      book_subject_id: adopt.bookSubjectId,
    };
  }

  function laneRows(batchId: string, lane: string) {
    return [...captures.entries()]
      .filter(([key]) => key.startsWith(`${batchId}.`))
      .map(([, capture]) => ({ ...capture, hidden: base.hidden.has(capture.item_id) }))
      .filter((capture) => (lane === "visible" ? capture.lane !== "rejects" && !capture.hidden : capture.lane === lane))
      .sort((a, b) => b.claim_day - a.claim_day || (a.item_id < b.item_id ? 1 : a.item_id > b.item_id ? -1 : 0));
  }

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    switch (command) {
      case "sourcebook.adopt.preview": {
        adopt.previewInputs.push(input);
        if (adopt.previewFailure) throw adopt.previewFailure;
        previewSeq += 1;
        const run: Run = { run_id: `preview-${previewSeq}`, kind: "adopt_preview", reads: 0, cancelled: false, input };
        runs.set(run.run_id, run);
        return { run_id: run.run_id };
      }
      case "sourcebook.adopt.start": {
        adopt.startInputs.push({ input, operationId });
        if (!operationId) throw new Error("a start needs an operation id");
        if (adopt.startFailure) throw adopt.startFailure;
        if (typeof input.book_subject_id === "string") adopt.bookSubjectId = input.book_subject_id;
        const run: Run = { run_id: operationId, kind: "adopt", reads: 0, cancelled: false, input };
        runs.set(run.run_id, run);
        adopt.batches = adopt.batches.filter((batch) => batch.batch_id !== BATCH);
        adopt.batches.push(batchAnswer(BATCH, LABEL, "running", run.run_id));
        return { run_id: run.run_id, batch_id: BATCH };
      }
      case "sourcebook.adopt.batches": return { batches: adopt.batches.map((batch) => ({ ...batch })) };
      case "sourcebook.adopt.page": {
        const rows = laneRows(input.batch_id as string, input.lane as string).filter((row) => input.day === null || input.day === undefined || row.claim_day === input.day);
        const cursor = input.cursor as { claim_day: number; item_id: string } | null;
        const start = cursor ? rows.findIndex((row) => row.claim_day === cursor.claim_day && row.item_id === cursor.item_id) + 1 : 0;
        const limit = Math.min(Number(input.limit), adopt.pageCap);
        if (!(Number(input.limit) >= 1 && Number(input.limit) <= 400)) throw { code: "INVALID_INPUT", message: "limit 1 to 400" };
        const page = rows.slice(start, start + limit);
        const last = page[page.length - 1];
        return {
          rows: page.map((row) => ({ item_id: row.item_id, scrape_id: row.scrape_id, claim_day: row.claim_day, claim_day_basis: row.claim_day_basis, lane: row.lane, hidden: row.hidden })),
          next_cursor: start + page.length < rows.length && last ? { claim_day: last.claim_day, item_id: last.item_id } : null,
          plan: "idx_sb_capture_lane", elapsed_ms: 1,
        };
      }
      case "sourcebook.adopt.days": {
        const rows = laneRows(input.batch_id as string, input.lane as string);
        const days = new Map<number, number>();
        for (const row of rows) if (row.claim_day > 0) days.set(row.claim_day, (days.get(row.claim_day) ?? 0) + 1);
        return { days: [...days.entries()].sort((a, b) => b[0] - a[0]).map(([day, n]) => ({ day, count: n })), undated: rows.filter((row) => row.claim_day === 0).length, total: rows.length, elapsed_ms: 1 };
      }
      case "sourcebook.run.status": {
        const run = runs.get(input.run_id as string);
        if (!run) return base.handle(command, input, operationId);
        run.reads += 1;
        const head = { run_id: run.run_id, kind: run.kind, started_at_ms: 1, phase: run.kind === "adopt" ? "chunk" : "hash" };
        const total = 5303;
        if (run.cancelled) {
          return { ...head, state: "cancelled", progress: { phase: "chunk", done: 2140, total, per_item_ms: 1100 }, ended_at_ms: 2, report: run.kind === "adopt" ? { ...runReport(), captures_written: 2140, hidden_set: 0, cancelled: true } : null, error: null };
        }
        if (run.reads <= adopt.runningReads) {
          return { ...head, state: "running", progress: run.kind === "adopt" ? { phase: "chunk", done: 2140, total, per_item_ms: 1100 } : { phase: "hash", done: 1240, total, per_item_ms: null }, ended_at_ms: null, report: null, error: null };
        }
        if (run.kind === "adopt_preview") return { ...head, state: "done", progress: { phase: "hash", done: total, total, per_item_ms: null }, ended_at_ms: 2, report: { report: sampleReport(adopt.variant) }, error: null };
        if (!captures.size) seedBatch("done", null);
        adopt.batches = adopt.batches.map((batch) => (batch.batch_id === BATCH ? batchAnswer(BATCH, LABEL, "done", null) : batch));
        return { ...head, state: "done", progress: { phase: "end", done: total, total, per_item_ms: 1100 }, ended_at_ms: 2, report: runReport(), error: null };
      }
      case "sourcebook.run.cancel": {
        const run = runs.get(input.run_id as string);
        if (!run) return base.handle(command, input, operationId);
        run.cancelled = true;
        if (run.kind === "adopt") adopt.batches = adopt.batches.map((batch) => (batch.batch_id === BATCH ? { ...batch, state: "stopped", run_id: null, counts: { ...(batch.counts as object), total: 2140 } } : batch));
        return { cancelled: true, state: "running" };
      }
      case "sourcebook.item.get": {
        const answer = base.handle(command, input, operationId) as Record<string, unknown>;
        const own = [...captures.entries()].filter(([, capture]) => capture.item_id === input.item_id);
        if (!own.length) return answer;
        return {
          ...answer,
          brought_in: own.map(([key, capture]) => ({
            batch_id: key.split(".")[0], label: key.startsWith(BATCH) ? LABEL : "task_other", lane: capture.lane, lanes: capture.lanes, claim_day: capture.claim_day,
            claim_day_basis: capture.claim_day_basis, claims: capture.claims, claims_dropped: capture.claims_dropped,
          })),
        };
      }
      default: return base.handle(command, input, operationId);
    }
  }

  function runReport() {
    return {
      pictures: 5303, registered: 5301, linked: 5301, copied: 0, known: 2, removed_skipped: 0, changed: 0, failed: [], failed_total: 0, captures_written: 5303,
      hidden_set: 543, accounts_defined: 21, book_added: 0, chunks: 107, max_hold_ms: 180, cancelled: false, elapsed_ms: 5_830_000,
    };
  }

  const api = {
    ...base,
    handle,
    captures, adoptRuns: runs, adopt, seedBatch, laneCount,
    reset() {
      base.reset();
      captures.clear();
      runs.clear();
      previewSeq = 0;
      Object.assign(adopt, { variant: "same", previewFailure: null, startFailure: null, runningReads: 1, pageCap: 400, batches: [], bookSubjectId: null, previewInputs: [], startInputs: [] });
    },
  };
  return api;
}

export type AdoptFake = ReturnType<typeof createAdoptFake>;

/** The bridge port and GET /agent/capabilities answered as an installed or an isolated --agent-headless profile would. */
export function bridgeProbe(profile: "surrealdb_installed" | "surrealdb_normal_start_copy" | null) {
  const asked: string[] = [];
  return {
    asked,
    probe: {
      port: async () => (profile === null ? null : 51234),
      fetch: async (url: string) => {
        asked.push(url);
        return { ok: true, json: async () => ({ profile, agent_headless: profile === "surrealdb_normal_start_copy", app_version: "0.2.1" }) };
      },
    },
  };
}
