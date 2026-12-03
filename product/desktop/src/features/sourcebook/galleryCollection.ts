import type { RowsPage } from "../../lib/usePagedRows";
import type { GalleryItem, GalleryKind } from "./galleryModel";
import { sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";

/**
 * WP-0359 interface.frontend.collection, with lead decision d1-cold-first-screen: sourcebook.gallery.page
 * answers lean rows (sb_full false) newest first with a keyset cursor; the first call of a view asks for a
 * small page so a cold store answers quickly. Full rows (the engine's hydrated row) come from
 * sourcebook.gallery.rows in small batches, only for tiles in view and for the viewer. The total comes from
 * sourcebook.gallery.count, asked after the first page.
 */
export type GalleryCursor = { created_at_ms: number; item_id: string };
export type GalleryRequest = { view: GalleryKind; query: string | null; favourite_ids: string[] };
export type GalleryPageAnswer = { rows: GalleryItem[]; next_cursor: GalleryCursor | null; plan: string; chunks: number; scanned: number; elapsed_ms: number };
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
};

export function galleryRequest(kind: GalleryKind, query: string, favouriteIds: readonly string[]): GalleryRequest {
  return { view: kind, query: query.trim() ? query : null, favourite_ids: kind === "favourites" ? [...favouriteIds] : [] };
}

const defaultCall: GalleryCall = (command, input, view) => sourcebookInvoke(command, input, { requestId: sourcebookRequestId(command, view) });

/** Exact total when the walk ended or the count arrived exact; otherwise null. */
export function exactTotal(status: GalleryCollectionStatus): number | null {
  if (!status.more) return status.known;
  return status.count?.exact ? status.count.total : null;
}

/** "N items" when the total is exact, "N+ items" while it is not. */
export function galleryCountText(status: GalleryCollectionStatus): string {
  const exact = exactTotal(status);
  if (exact !== null) return `${exact.toLocaleString()} ${exact === 1 ? "item" : "items"}`;
  return `${Math.max(status.known, status.count?.total ?? 0).toLocaleString()}+ items`;
}

/** The viewer's N in "i / N": exact or "N+". */
export function galleryTotalText(status: GalleryCollectionStatus): string {
  const exact = exactTotal(status);
  return exact !== null ? String(exact) : `${Math.max(status.known, status.count?.total ?? 0)}+`;
}

/** A row is lean until sourcebook.gallery.rows replaced it (rows without the flag count as full). */
export const isFullRow = (item: GalleryItem | undefined): boolean => item !== undefined && item.sb_full !== false;

const keyset = (row: GalleryItem): GalleryCursor => ({ created_at_ms: row.created_at_ms, item_id: row.id });

export function createGalleryCollection(request: GalleryRequest, call: GalleryCall = defaultCall) {
  const P = GALLERY_PAGE_SIZE;
  const listeners = new Set<() => void>();
  let epoch = 0;
  /** starts[p]: the cursor grid page p begins after (null for page 0). Every plan continues after a row's keyset. */
  let starts = new Map<number, GalleryCursor | null>([[0, null]]);
  let pages = new Map<number, GalleryItem[]>();
  /** Rows read past the last whole page, and the server's cursor after them. */
  let pending: { page: number; rows: GalleryItem[]; cursor: GalleryCursor | null } | null = null;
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
  let snapshot: GalleryCollectionStatus = { known: 0, more: true, count: null, countError: null, fullVersion: 0, missing: 0, fullError: null };
  let chain: Promise<unknown> = Promise.resolve();

  const publish = () => {
    snapshot = { known, more: end === null, count, countError, fullVersion, missing: missing.size, fullError };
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
    call<GalleryCountAnswer>("sourcebook.gallery.count", { view: request.view, favourite_ids: favouriteIds(), query: request.query }, request.view)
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
    let cursor: GalleryCursor | null;
    if (pending && pending.page <= target) {
      ({ page, rows, cursor } = pending);
      rows = [...rows];
    } else {
      page = target;
      while (!starts.has(page)) page -= 1;
      rows = [];
      cursor = starts.get(page) ?? null;
    }
    let ended = false;
    for (let calls = 0; ; calls += 1) {
      const need = (target - page + 1) * P - rows.length;
      if (need <= 0) break;
      if (calls >= MAX_CALLS_PER_FILL) throw new Error("The gallery page did not fill; reload the gallery.");
      const first = page === 0 && rows.length === 0 && cursor === null;
      const limit = first ? P : Math.min(200, Math.max(need, GALLERY_LATER_LIMIT));
      const answer = await call<GalleryPageAnswer>("sourcebook.gallery.page", { view: request.view, cursor, limit, favourite_ids: favouriteIds(), query: request.query }, request.view);
      if (forEpoch !== epoch) return;
      if (!Array.isArray(answer.rows) || answer.rows.length > limit) throw new Error("The gallery page had more rows than asked for.");
      rows.push(...answer.rows);
      cursor = answer.next_cursor ?? null;
      if (cursor === null) { ended = true; break; }
    }
    while (rows.length >= P) {
      const whole = rows.slice(0, P);
      rows = rows.slice(P);
      remember(page, whole);
      starts.set(page + 1, keyset(whole[P - 1]));
      page += 1;
    }
    if (ended) {
      end = page * P + rows.length;
      if (rows.length > 0) remember(page, rows);
      pending = null;
    } else if (!pending || page >= pending.page) {
      pending = { page, rows, cursor };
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
      const answer = await call<GalleryRowsAnswer>("sourcebook.gallery.rows", { item_ids: batch, query: request.query }, request.view);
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
      starts = new Map([[0, null]]);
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
  };
}

export type GalleryCollection = ReturnType<typeof createGalleryCollection>;
