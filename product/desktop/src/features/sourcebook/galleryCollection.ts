import type { RowsPage } from "../../lib/usePagedRows";
import { groupDigits, type GalleryItem, type GalleryKind } from "./galleryModel";
import { sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";

/**
 * WP-0359 interface.frontend.collection, with lead decision d1-cold-first-screen: sourcebook.gallery.page
 * answers lean rows (sb_full false) newest first with a keyset cursor; the first call of a view asks for a
 * small page so a cold store answers quickly. Full rows (the engine's hydrated row) come from
 * sourcebook.gallery.rows in small batches, only for tiles in view and for the viewer. The total comes from
 * sourcebook.gallery.count, asked after the first page.
 */
/** WP-0361: a book view's cursor may carry book_when_ms (VV-0361-TD-030); it is passed back unread. */
export type GalleryCursor = { created_at_ms: number; item_id: string; pos?: string | null; find_pos?: number | null; book_when_ms?: number | null };
/**
 * WP-0360: `tag_ids` (0 to 4 tags, an item must carry all) and `album_id` (0 or 1 album) filter every view. WP-0361:
 * `subject_id` (0 or 1, the book of that subject) and `source_key` (0 or 1, "Everything from this source").
 */
export type GalleryRequest = { view: GalleryKind; query: string | null; favourite_ids: string[]; tag_ids: string[]; album_id: string | null; subject_id: string | null; source_key: string | null };
export type GalleryFilters = { tagIds?: readonly string[]; albumId?: string | null; subjectId?: string | null; sourceKey?: string | null };
/** WP-0361: the first page of a book (subject_id, no cursor) also answers the book's open-sync run id (MT-04, relayed by the lead). */
export type GalleryPageAnswer = { rows: GalleryItem[]; next_cursor: GalleryCursor | null; plan: string; chunks: number; scanned: number; elapsed_ms: number; sync_run_id?: string | null };
export type GalleryRowsAnswer = { rows: GalleryItem[]; missing: string[]; elapsed_ms: number };
export type GalleryCountAnswer = { total: number; exact: boolean; elapsed_ms: number };
export type GalleryCall = <T>(command: string, input: Record<string, unknown>, view: GalleryKind) => Promise<T>;

/** Rows per grid page; also the limit of a view's first page call (the walk reads limit x 1.5 + 8 records). */
export const GALLERY_PAGE_SIZE = 48;
/** Limit of the later page calls: four grid pages per call. */
export const GALLERY_LATER_LIMIT = 192;
/** Ids per sourcebook.gallery.rows call for tiles in view (the command takes at most 50). */
export const FULL_ROWS_BATCH = 24;
/** While the walk has more rows, the grid shows this many placeholders past the last known row. */
const GROW = 200;
const MAX_CALLS_PER_FILL = 1_000;
const CACHED_PAGES = 64;

export type GalleryCollectionStatus = {
  /** Rows known to exist: the end of the rows read so far. */
  known: number;
  /** The newest-first walk has not reached the end of the view. */
  more: boolean;
  count: GalleryCountAnswer | null;
  countError: string | null;
  /** Rises each time full rows arrive. */
  fullVersion: number;
  /** Ids sourcebook.gallery.rows reported as gone; the view re-reads when this grows. */
  missing: number;
  fullError: string | null;
  /** WP-0361: the book update the view's first page answered (sync_run_id), followed on the filter line. */
  syncRunId: string | null;
};

export function galleryRequest(kind: GalleryKind, query: string, favouriteIds: readonly string[], filters: GalleryFilters = {}): GalleryRequest {
  return {
    view: kind,
    query: query.trim() ? query : null,
    favourite_ids: kind === "favourites" ? [...favouriteIds] : [],
    tag_ids: [...(filters.tagIds ?? [])],
    album_id: filters.albumId ?? null,
    subject_id: filters.subjectId ?? null,
    source_key: filters.sourceKey ?? null,
  };
}

/**
 * Album order (pos) and Find order (find_pos) continue only from the server's own cursor (VV-0360-TD-016:
 * next_cursor is passed back unread); a row's keyset continues the date-ordered plans (all, kinds, tag views).
 * WP-0361: a book (book_when_ms, item_id) and a source view (sorted like a book) also continue only from the
 * server's cursor, since a lean row does not carry their ordering key.
 */
export const keysetPlan = (request: GalleryRequest): boolean =>
  request.album_id === null && request.query === null && (request.subject_id ?? null) === null && (request.source_key ?? null) === null;

/** The filters every view call carries (page, count; rows takes the Subject and source filters for its marks). */
const viewFilters = (request: GalleryRequest) => ({ tag_ids: request.tag_ids, album_id: request.album_id, subject_id: request.subject_id ?? null, source_key: request.source_key ?? null });

const defaultCall: GalleryCall = (command, input, view) => sourcebookInvoke(command, input, { requestId: sourcebookRequestId(command, view) });

/** Exact total when the walk ended or the count arrived exact; otherwise null. */
export function exactTotal(status: GalleryCollectionStatus): number | null {
  if (!status.more) return status.known;
  return status.count?.exact ? status.count.total : null;
}

/** "N items" when the total is exact, "N+ items" while it is not. */
export function galleryCountText(status: GalleryCollectionStatus): string {
  const exact = exactTotal(status);
  if (exact !== null) return `${groupDigits(exact)} ${exact === 1 ? "item" : "items"}`;
  return `${groupDigits(Math.max(status.known, status.count?.total ?? 0))}+ items`;
}

/** The viewer's N in "i / N": exact or "N+". */
export function galleryTotalText(status: GalleryCollectionStatus): string {
  const exact = exactTotal(status);
  return exact !== null ? String(exact) : `${Math.max(status.known, status.count?.total ?? 0)}+`;
}

/** A row is lean until sourcebook.gallery.rows replaced it (rows without the flag count as full). */
export const isFullRow = (item: GalleryItem | undefined): boolean => item !== undefined && item.sb_full !== false;

const keyset = (row: GalleryItem): GalleryCursor => ({ created_at_ms: row.created_at_ms, item_id: row.id });

/** Where a grid page begins: after `cursor` (null: the view's start), skipping `skip` rows of that call's answer. */
type PageStart = { cursor: GalleryCursor | null; skip: number };

export function createGalleryCollection(request: GalleryRequest, call: GalleryCall = defaultCall) {
  const P = GALLERY_PAGE_SIZE;
  const anchored = !keysetPlan(request);
  const listeners = new Set<() => void>();
  let epoch = 0;
  /**
   * starts[p]: where grid page p begins. Date-ordered plans continue after a row's keyset; album and Find
   * plans continue from the server cursor that began the answer holding the page's first row, skipping the
   * rows before it.
   */
  let starts = new Map<number, PageStart>([[0, { cursor: null, skip: 0 }]]);
  let pages = new Map<number, GalleryItem[]>();
  /** Rows read past the last whole page, where each of them begins, and the server's cursor after them. */
  let pending: { page: number; rows: GalleryItem[]; marks: PageStart[]; cursor: GalleryCursor | null } | null = null;
  let end: number | null = null;
  let known = 0;
  let count: GalleryCountAnswer | null = null;
  let countError: string | null = null;
  let countStarted = false;
  const full = new Map<string, GalleryItem>();
  const missing = new Set<string>();
  const requested = new Set<string>();
  let queue: string[] = [];
  let fullFlight = false;
  let fullVersion = 0;
  let fullError: string | null = null;
  let syncRunId: string | null = null;
  let snapshot: GalleryCollectionStatus = { known: 0, more: true, count: null, countError: null, fullVersion: 0, missing: 0, fullError: null, syncRunId: null };
  let chain: Promise<unknown> = Promise.resolve();

  const publish = () => {
    snapshot = { known, more: end === null, count, countError, fullVersion, missing: missing.size, fullError, syncRunId };
    for (const listener of [...listeners]) listener();
  };

  const favouriteIds = () => (request.view === "favourites" ? request.favourite_ids : []);

  const remember = (page: number, rows: GalleryItem[]) => {
    pages.delete(page);
    pages.set(page, rows);
    while (pages.size > CACHED_PAGES) pages.delete(pages.keys().next().value as number);
  };

  const startCount = (forEpoch: number) => {
    if (countStarted || end !== null) return;
    countStarted = true;
    call<GalleryCountAnswer>("sourcebook.gallery.count", { view: request.view, favourite_ids: favouriteIds(), query: request.query, ...viewFilters(request) }, request.view)
      .then((answer) => {
        if (forEpoch !== epoch) return;
        if (!Number.isSafeInteger(answer.total) || answer.total < 0) throw new Error("The gallery count was not a whole number.");
        count = answer;
        publish();
      })
      .catch((error: unknown) => {
        if (forEpoch !== epoch) return;
        countError = toSourcebookError(error).message;
        publish();
      });
  };

  /** Reads on from the nearest known point until grid page `target` is whole or the view ends. */
  async function fill(target: number, forEpoch: number): Promise<void> {
    let page: number;
    let rows: GalleryItem[];
    let marks: PageStart[];
    let cursor: GalleryCursor | null;
    let drop = 0;
    if (pending && pending.page <= target) {
      ({ page, cursor } = pending);
      rows = [...pending.rows];
      marks = [...pending.marks];
    } else {
      page = target;
      while (!starts.has(page)) page -= 1;
      rows = [];
      marks = [];
      const begin = starts.get(page)!;
      cursor = begin.cursor;
      drop = begin.skip;
    }
    let ended = false;
    for (let calls = 0; ; calls += 1) {
      const need = (target - page + 1) * P - rows.length;
      if (need <= 0) break;
      if (calls >= MAX_CALLS_PER_FILL) throw new Error("The gallery page did not fill; reload the gallery.");
      const first = page === 0 && rows.length === 0 && cursor === null;
      const limit = first ? P : Math.min(200, Math.max(need + drop, GALLERY_LATER_LIMIT));
      const from = cursor;
      const answer = await call<GalleryPageAnswer>("sourcebook.gallery.page", { view: request.view, cursor: from, limit, favourite_ids: favouriteIds(), query: request.query, ...viewFilters(request) }, request.view);
      if (forEpoch !== epoch) return;
      if (!Array.isArray(answer.rows) || answer.rows.length > limit) throw new Error("The gallery page had more rows than asked for.");
      answer.rows.forEach((row, index) => {
        if (drop > 0) { drop -= 1; return; }
        rows.push(row);
        marks.push({ cursor: from, skip: index });
      });
      if (from === null && request.subject_id && typeof answer.sync_run_id === "string" && answer.sync_run_id) syncRunId = answer.sync_run_id;
      cursor = answer.next_cursor ?? null;
      if (cursor === null) { ended = true; break; }
    }
    while (rows.length >= P) {
      const whole = rows.slice(0, P);
      rows = rows.slice(P);
      marks = marks.slice(P);
      remember(page, whole);
      const next = anchored ? marks[0] ?? (cursor === null ? null : { cursor, skip: 0 }) : { cursor: keyset(whole[P - 1]), skip: 0 };
      if (next) starts.set(page + 1, next);
      page += 1;
    }
    if (ended) {
      end = page * P + rows.length;
      if (rows.length > 0) remember(page, rows);
      pending = null;
    } else if (!pending || page >= pending.page) {
      pending = { page, rows, marks, cursor };
    }
    known = Math.max(known, page * P + rows.length);
    publish();
    startCount(forEpoch);
  }

  function total(): number {
    if (end !== null) return end;
    if (count?.exact) return Math.max(count.total, known + 1);
    return known + GROW;
  }

  async function rowsOf(page: number, forEpoch: number): Promise<GalleryItem[]> {
    const cached = pages.get(page);
    if (cached) return cached;
    if (end !== null && page * P >= end) return [];
    await fill(page, forEpoch);
    if (forEpoch !== epoch) return [];
    return pages.get(page) ?? [];
  }

  async function pumpFull(): Promise<void> {
    if (fullFlight || queue.length === 0) return;
    const batch = queue.slice(0, FULL_ROWS_BATCH);
    queue = queue.slice(FULL_ROWS_BATCH);
    fullFlight = true;
    try {
      const answer = await call<GalleryRowsAnswer>("sourcebook.gallery.rows", { item_ids: batch, query: request.query, subject_id: request.subject_id ?? null, source_key: request.source_key ?? null }, request.view);
      for (const row of answer.rows ?? []) full.set(row.id, row);
      for (const id of answer.missing ?? []) missing.add(id);
      fullError = null;
      fullVersion += 1;
    } catch (error) {
      // Not counted as requested any more, so the next look at these tiles asks again.
      for (const id of batch) requested.delete(id);
      fullError = toSourcebookError(error).message;
    } finally {
      fullFlight = false;
      publish();
      void pumpFull();
    }
  }

  return {
    request,
    /** The loadPage(offset, limit) contract usePagedRows expects (pageSize GALLERY_PAGE_SIZE); pages load in order. */
    loadPage(offset: number, limit: number): Promise<RowsPage<GalleryItem>> {
      const run = async (): Promise<RowsPage<GalleryItem>> => {
        // An invalidate() during a load starts the load again from the new chain.
        for (;;) {
          const forEpoch = epoch;
          const page = Math.floor(offset / P);
          const rows = await rowsOf(page, forEpoch);
          if (forEpoch !== epoch) continue;
          const start = offset - page * P;
          return { items: rows.slice(start, start + Math.min(limit, P)), total: total() };
        }
      };
      const result = chain.then(run, run);
      chain = result.catch(() => undefined);
      return result;
    },
    status: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** The full row of an item when it arrived. */
    full: (itemId: string): GalleryItem | undefined => full.get(itemId),
    /** Asks for full rows of lean items, FULL_ROWS_BATCH ids per call; `first` puts them ahead of tiles (the viewer). */
    requestFull(itemIds: readonly string[], first = false) {
      // `first` may move a waiting id ahead; an id already sent is never asked twice.
      const fresh = itemIds.filter((id) => !full.has(id) && !missing.has(id) && (first ? !requested.has(id) || queue.includes(id) : !requested.has(id)));
      if (!fresh.length) return;
      for (const id of fresh) requested.add(id);
      queue = first ? [...fresh, ...queue.filter((id) => !fresh.includes(id))] : [...queue, ...fresh];
      void pumpFull();
    },
    /** Drops the cursor chain, the cached pages, the count and the missing list (after a hide, show again or a gone item). */
    invalidate() {
      epoch += 1;
      starts = new Map([[0, { cursor: null, skip: 0 }]]);
      pages = new Map();
      pending = null;
      end = null;
      known = 0;
      count = null;
      countError = null;
      countStarted = false;
      missing.clear();
      publish();
    },
    /** Forgets the full rows read so far (WP-0360: after tags changed, tiles ask again for rows with fresh tag marks). */
    dropFull() {
      full.clear();
      requested.clear();
      queue = [];
      fullVersion += 1;
      publish();
    },
  };
}

export type GalleryCollection = ReturnType<typeof createGalleryCollection>;
