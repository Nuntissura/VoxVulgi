import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { VirtualCollection } from "../../components/VirtualCollection";
import { UI_PREFERENCES_CHANGED, safeLocalStorageGet, verifiedLocalStorageSet } from "../../lib/persist";
import { usePagedRows } from "../../lib/usePagedRows";
import { readFavourites } from "../../shared/favourites";
import { galleryTileLoader, type TileHandle } from "../../shared/tiles/tileLoader";
import { galleryTiles } from "../../shared/tiles/tilesSettled";
import { BulkRunLine, useTagRuns, type RunTarget } from "./BulkRunLine";
import { BucketBar, type BucketChoice } from "./BucketBar";
import { FacialFolderBar, SendToFacialButton, useFacialFolder } from "./FacialFolderBar";
import { FaceBatchReview } from "./FaceBatchReview";
import { FaceGroupReview } from "./FaceGroupReview";
import { faceReadAction } from "./FaceReview";
import { FaceStillsPanel } from "./FaceStillsPanel";
import { MAX_GROUP_ITEMS, MIN_GROUP_ITEMS } from "./faceReviewApi";
import { GalleryPeopleSearch } from "./FaceReviewSearch";
import { GalleryTile } from "./GalleryTile";
import { SelectionBar, type SelectionAction } from "./SelectionBar";
import { FilterLine, SubjectMenu, useBookOpen, useBookUpdate } from "./SubjectMenu";
import { POP_GAP, POP_WIDTH, TagDrawer, TagMenu, frameBox, placePopover, type PopoverPlace } from "./TagMenus";
import { createSubjectCatalog, labelOf, tileWhoText } from "./subjectCatalog";
import { GALLERY_PAGE_SIZE, createGalleryCollection, exactTotal, galleryCountText, galleryRequest, galleryTotalText, isFullRow, type GalleryCall } from "./galleryCollection";
import {
  CAPTIONS_KEY,
  FIND_DELAY_MS,
  GALLERY_KINDS,
  SB_IDS,
  TILE_SIZE,
  TILE_SIZE_KEY,
  clampTileSize,
  groupDigits,
  hasTile,
  idFor,
  mediaKind,
  nextSlideshowIndex,
  tileColumns,
  type GalleryItem,
  type GalleryKind,
  type MediaKind,
} from "./galleryModel";
import { MAX_SELECTION, MAX_TAG_FILTERS, defineTag, sourcebookInvoke, sourcebookRequestId, toSourcebookError, type TagKind } from "./sourcebookApi";
import { dayFromText, dayText, isoDay, readCalendarPage, todayOf, type EventRowAnswer } from "./calendarApi";
import { createTagCatalog, tileTagText } from "./tagCatalog";

const GRID_GAP = 12;
const ROW_GAP = 14;
/** Title, source and date, and (WP-0360) the tag chip line. */
const CAPTION_HEIGHT = 58;

/** A full row replaces the lean one; the lean row's Find, tag, subject and book marks stay when the full row has none. */
function withMarks(lean: GalleryItem, full: GalleryItem | undefined): GalleryItem {
  if (!full) return lean;
  const keep = (full.sb_match == null && lean.sb_match != null) || (full.sb_tag_ids === undefined && lean.sb_tag_ids !== undefined);
  const merged = keep ? { ...full, sb_match: full.sb_match ?? lean.sb_match, sb_tag_ids: full.sb_tag_ids ?? lean.sb_tag_ids, sb_tag_more: full.sb_tag_more ?? lean.sb_tag_more } : full;
  const keepWho = (full.sb_who === undefined && lean.sb_who !== undefined) || (full.sb_book == null && lean.sb_book != null);
  const withWho = keepWho ? { ...merged, sb_who: full.sb_who ?? lean.sb_who, sb_who_more: full.sb_who_more ?? lean.sb_who_more, sb_book: full.sb_book ?? lean.sb_book } : merged;
  // WP-0362: the event mark (sb_event) of the page row stays on the full row.
  return full.sb_event === undefined && lean.sb_event !== undefined ? { ...withWho, sb_event: lean.sb_event } : withWho;
}

/**
 * WP-0362 (VV-0362-POLICY-039, TD-034; decision gallery-viewer): the Event, When and Where filters go to sourcebook.gallery.page and
 * .count as event_id, from_day, to_day and place; tag, album, subject and Find still apply on top.
 */
export type EventFilters = { event: { id: string; name: string } | null; when: { from: number; to: number } | null; place: string | null };
export const NO_EVENT_FILTERS: EventFilters = { event: null, when: null, place: null };
export function eventFilterInput(filters: EventFilters): Record<string, unknown> {
  return {
    ...(filters.event ? { event_id: filters.event.id } : {}),
    ...(filters.when ? { from_day: filters.when.from, to_day: filters.when.to } : {}),
    ...(filters.place ? { place: filters.place } : {}),
  };
}
export const hasEventFilters = (filters: EventFilters) => Boolean(filters.event || filters.when || filters.place);
export const WHEN_WHERE_HINT = "Date range and place pick pictures by the event they are placed on; pictures with no event are under No event yet.";
export const VIEW_RUN_EVENT_TEXT = "Tag this view… and Send to Facial… do not take the Event, When or Where filter yet; remove those filters, or pick the pictures with Select.";
/** "1 Nov 2025 – 31 Dec 2025". */
export const whenText = (when: { from: number; to: number }) => `${dayText(when.from, { weekday: false })} – ${dayText(when.to, { weekday: false })}`;

function readPreference(key: string): string | null {
  try {
    return safeLocalStorageGet(key);
  } catch {
    return null;
  }
}

function savePreference(key: string, value: string) {
  void verifiedLocalStorageSet(key, value).catch(() => undefined);
}

const sameIds = (a: Set<string>, b: Set<string>) => a.size === b.size && [...a].every((id) => b.has(id));

export type ViewerState = { index: number; slideshow: boolean };

/** Gallery state shared by the grid and the viewer the page hosts. */
export function useGallery(visible: boolean) {
  const registry = galleryTiles;
  const loader = galleryTileLoader();
  const [kind, setKindState] = useState<GalleryKind>("all");
  const [findText, setFindText] = useState("");
  const [query, setQuery] = useState("");
  const [favourites, setFavouritesState] = useState<Set<string>>(() => readFavourites());
  const [captions, setCaptionsState] = useState(() => readPreference(CAPTIONS_KEY) !== "0");
  const [tileSize, setTileSizeState] = useState(() => clampTileSize(readPreference(TILE_SIZE_KEY) ?? TILE_SIZE.default));
  const [viewer, setViewer] = useState<ViewerState | null>(null);
  const [notice, setNotice] = useState("");
  const [saveNotice, setSaveNotice] = useState("");
  // Note and hide changes made in this session show at once; the next page read carries the stored flags.
  const [noteMarks, setNoteMarks] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const [hiddenMarks, setHiddenMarks] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  // WP-0360: tag and album filters, the tag list, Select mode, and tag changes made in the viewer this session.
  const [tagIds, setTagIds] = useState<string[]>([]);
  const [albumId, setAlbumId] = useState<string | null>(null);
  const catalog = useMemo(() => createTagCatalog(), []);
  const catalogState = useSyncExternalStore(catalog.subscribe, catalog.snapshot);
  const [selecting, setSelecting] = useState(false);
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set());
  const [tagMarks, setTagMarks] = useState<ReadonlyMap<string, string[]>>(() => new Map());
  // WP-0361: the Subject filter (one book at a time), "Everything from this source", and the subjects list.
  const [subjectId, setSubjectId] = useState<string | null>(null);
  const [source, setSource] = useState<{ key: string; label: string } | null>(null);
  const subjects = useMemo(() => createSubjectCatalog(), []);
  const subjectsState = useSyncExternalStore(subjects.subscribe, subjects.snapshot);
  const [whoMarks, setWhoMarks] = useState<ReadonlyMap<string, string[]>>(() => new Map());
  const [refreshWanted, setRefreshWanted] = useState(0);
  const [eventFilters, setEventFilters] = useState<EventFilters>(NO_EVENT_FILTERS);
  const [filterLabel, setFilterLabel] = useState<string | null>(null);
  const [range, setRange] = useState<[number, number]>([0, 0]);
  const [grid, setGrid] = useState({ width: 0, height: 0 });
  const rangeRef = useRef<[number, number]>([0, 0]);

  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(findText), FIND_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [findText]);

  const setFavourites = useCallback((next: Set<string>) => setFavouritesState((current) => (sameIds(current, next) ? current : next)), []);
  useEffect(() => {
    const reread = () => setFavourites(readFavourites());
    window.addEventListener(UI_PREFERENCES_CHANGED, reread);
    return () => window.removeEventListener(UI_PREFERENCES_CHANGED, reread);
  }, [setFavourites]);
  useEffect(() => { if (visible) setFavourites(readFavourites()); }, [visible, setFavourites]);
  useEffect(() => { if (visible) void catalog.refresh(); }, [visible, catalog]);
  useEffect(() => { if (visible) void subjects.refresh(); }, [visible, subjects]);

  useEffect(() => {
    registry.setPage({ mounted: true, visible });
  }, [registry, visible]);
  useEffect(() => () => registry.setPage({ mounted: false, visible: false }), [registry]);

  const favouriteIds = kind === "favourites" ? [...favourites] : [];
  const sourceKey = source?.key ?? null;
  const request = useMemo(() => galleryRequest(kind, query, favouriteIds, { tagIds, albumId, subjectId, sourceKey }), [kind, query, favouriteIds.join("\n"), tagIds.join("\n"), albumId, subjectId, sourceKey]);
  const eventInput = useMemo(() => eventFilterInput(eventFilters), [eventFilters]);
  const eventKey = JSON.stringify(eventInput);
  const queryKey = useMemo(() => JSON.stringify({ ...request, ...eventInput }), [request, eventKey]);
  // The page and count calls carry the event filters; the collection pages the event list like a source view (server order).
  const call = useMemo<GalleryCall>(() => <T,>(command: string, input: Record<string, unknown>, view: GalleryKind) => {
    const filtered = command === "sourcebook.gallery.page" || command === "sourcebook.gallery.count";
    return sourcebookInvoke<T>(command, filtered ? { ...input, ...eventInput } : input, { requestId: sourcebookRequestId(command, view) }).then((answer) => {
      if (command === "sourcebook.gallery.page" && !input.cursor) setFilterLabel(typeof (answer as { filter_label?: unknown })?.filter_label === "string" ? (answer as { filter_label: string }).filter_label : null);
      return answer;
    });
  }, [eventKey]);
  // Without an Event, When or Where filter the collection calls the backend as before; with one, through `call`.
  const collection = useMemo(() => (eventKey === "{}" ? createGalleryCollection(request) : createGalleryCollection(request, call)), [request, call]);
  const rows = usePagedRows<GalleryItem>({ queryKey, enabled: visible, pageSize: GALLERY_PAGE_SIZE, loadPage: collection.loadPage });
  const { ensureRange, getItem, total, loading, error, refresh } = rows;
  const status = useSyncExternalStore(collection.subscribe, collection.status);
  // Tiles render from the lean page row at once; the full row replaces it when it arrives (lead decision d1-cold-first-screen).
  const { fullVersion } = status;
  const itemAt = useCallback((index: number): GalleryItem | undefined => {
    const lean = getItem(index);
    return lean ? withMarks(lean, collection.full(lean.id)) : undefined;
  }, [getItem, collection, fullVersion]);

  // The count arrives after the first page; a page re-read (served from the collection's cache) carries it to the grid.
  const appliedCount = useRef<unknown>(null);
  useEffect(() => {
    if (status.count === appliedCount.current || loading) return;
    appliedCount.current = status.count;
    if (status.count) refresh({ preserveRange: true });
  }, [status.count, loading, refresh]);

  // After a hide or show again the view re-reads its cursor chain from the top and keeps its scroll position.
  const appliedRefresh = useRef(0);
  useEffect(() => {
    if (refreshWanted === appliedRefresh.current || loading) return;
    appliedRefresh.current = refreshWanted;
    collection.invalidate();
    refresh({ preserveRange: true });
  }, [refreshWanted, loading, collection, refresh]);

  // An item reported gone by sourcebook.gallery.rows leaves the view: re-read the chain like after a hide.
  const appliedMissing = useRef(0);
  useEffect(() => {
    if (status.missing > appliedMissing.current) setRefreshWanted((value) => value + 1);
    appliedMissing.current = status.missing;
  }, [status.missing]);

  useEffect(() => { registry.viewChanged(); }, [registry, queryKey]);

  const onRangeChange = useCallback((start: number, end: number) => {
    rangeRef.current = [start, end];
    setRange((current) => (current[0] === start && current[1] === end ? current : [start, end]));
    ensureRange(start, end);
  }, [ensureRange]);

  let rowsReady = error !== null || (!loading && total === 0);
  if (!rowsReady && total > 0) {
    rowsReady = true;
    for (let index = range[0]; index <= Math.min(range[1], total - 1); index += 1) {
      if (getItem(index) === undefined) { rowsReady = false; break; }
    }
  }
  useEffect(() => { registry.setRowsReady(rowsReady); }, [registry, rowsReady]);

  // Full rows for the tiles in view, FULL_ROWS_BATCH ids per sourcebook.gallery.rows call.
  useEffect(() => {
    if (!visible) return;
    const lean: string[] = [];
    for (let index = range[0]; index <= Math.min(range[1], total - 1); index += 1) {
      const item = getItem(index);
      if (item && !isFullRow(item) && !collection.full(item.id)) lean.push(item.id);
    }
    collection.requestFull(lean);
  }, [visible, range, total, getItem, rows.loadedItems, collection]);

  const gridCleanup = useRef<(() => void) | null>(null);
  const scrollElementRef = useCallback((element: HTMLDivElement | null) => {
    gridCleanup.current?.();
    gridCleanup.current = null;
    registry.setGrid(element);
    if (!element) return;
    const measure = () => setGrid((current) => (current.width === element.clientWidth && current.height === element.clientHeight ? current : { width: element.clientWidth, height: element.clientHeight }));
    measure();
    const onScroll = () => registry.viewChanged();
    element.addEventListener("scroll", onScroll, { passive: true });
    const Observer = element.ownerDocument.defaultView?.ResizeObserver;
    const observer = Observer ? new Observer(() => { measure(); registry.recompute(); }) : null;
    observer?.observe(element);
    gridCleanup.current = () => {
      element.removeEventListener("scroll", onScroll);
      observer?.disconnect();
    };
  }, [registry]);

  const columns = tileColumns(grid.width || tileSize + GRID_GAP, tileSize, GRID_GAP);
  const columnWidth = grid.width > 0 ? (grid.width - GRID_GAP * (columns - 1)) / columns : tileSize;
  const rowHeight = Math.round(columnWidth * 1.25) + (captions ? CAPTION_HEIGHT : 0) + ROW_GAP;

  const settled = useSyncExternalStore(registry.subscribe, () => registry.summary().settled);
  const screenItems = Math.max(1, Math.ceil((grid.height || rowHeight) / rowHeight)) * columns;
  useEffect(() => {
    if (!visible || !settled) return;
    const handles: TileHandle[] = [];
    for (let index = range[1] + 1; index <= Math.min(total - 1, range[1] + 2 * screenItems); index += 1) {
      const item = getItem(index);
      if (!item || !hasTile(mediaKind(item))) continue;
      handles.push(loader.request({ itemId: item.id, mediaPath: item.media_path ?? "", priority: "ahead", display: false }, () => undefined));
    }
    return () => { for (const handle of handles) handle.release(); };
  }, [visible, settled, range, screenItems, total, getItem, rows.loadedItems, loader]);

  const kindAt = useCallback((index: number): MediaKind | undefined => {
    const item = getItem(index);
    return item ? mediaKind(item) : undefined;
  }, [getItem]);
  const ensureFull = useCallback((itemId: string) => collection.requestFull([itemId], true), [collection]);
  const ensureIndex = useCallback((index: number) => ensureRange(index, index), [ensureRange]);

  return {
    registry,
    loader,
    kind,
    setKind: (next: GalleryKind) => { setNotice(""); setKindState(next); },
    findText,
    setFindText,
    favourites,
    setFavourites,
    captions,
    setCaptions: (next: boolean) => { setCaptionsState(next); savePreference(CAPTIONS_KEY, next ? "1" : "0"); },
    tileSize,
    setTileSize: (next: number) => { const size = clampTileSize(next); setTileSizeState(size); savePreference(TILE_SIZE_KEY, String(size)); },
    request,
    queryKey,
    rows,
    itemAt,
    ensureFull,
    columns,
    rowHeight,
    onRangeChange,
    scrollElementRef,
    notice,
    status,
    countText: galleryCountText(status),
    totalText: galleryTotalText(status),
    saveNotice,
    setSaveNotice,
    hasNote: (item: GalleryItem) => noteMarks.get(item.id) ?? item.sb_has_note === true,
    isHidden: (item: GalleryItem) => hiddenMarks.get(item.id) ?? item.sb_hidden === true,
    markNote: (itemId: string, hasNote: boolean) => setNoteMarks((current) => (current.get(itemId) === hasNote ? current : new Map(current).set(itemId, hasNote))),
    markHidden: (itemId: string, hidden: boolean) => {
      setHiddenMarks((current) => new Map(current).set(itemId, hidden));
      setRefreshWanted((value) => value + 1);
    },
    // WP-0360 tags and albums.
    catalog,
    catalogState,
    tagIds,
    albumId,
    /** Adds a tag filter, or removes it when it is on; at most MAX_TAG_FILTERS (an item must carry all). */
    toggleTagFilter: (tagId: string) => {
      setNotice("");
      setTagIds((current) => (current.includes(tagId) ? current.filter((id) => id !== tagId) : current.length >= MAX_TAG_FILTERS ? current : [...current, tagId]));
    },
    /** One album at a time: choosing another replaces it, choosing it again turns it off (VV-0360-POLICY-027 b). */
    chooseAlbum: (tagId: string) => { setNotice(""); setAlbumId((current) => (current === tagId ? null : tagId)); },
    removeFilter: (tagId: string) => {
      setTagIds((current) => current.filter((id) => id !== tagId));
      setAlbumId((current) => (current === tagId ? null : current));
    },
    clearFilters: () => { setTagIds([]); setAlbumId(null); setSubjectId(null); setSource(null); setEventFilters(NO_EVENT_FILTERS); },
    // WP-0362 Event, When and Where filters.
    eventFilters,
    filterLabel,
    eventFiltered: hasEventFilters(eventFilters),
    /** One event at a time: choosing another replaces it, choosing it again turns it off. */
    chooseEvent: (id: string, name: string) => { setNotice(""); setEventFilters((current) => ({ ...current, event: current.event?.id === id ? null : { id, name } })); },
    setWhen: (when: { from: number; to: number } | null) => { setNotice(""); setEventFilters((current) => ({ ...current, when })); },
    setPlace: (place: string | null) => { setNotice(""); setEventFilters((current) => ({ ...current, place: place && place.trim() ? place.trim() : null })); },
    eventNotice: (text: string) => setNotice(text),
    // WP-0361 subjects, books and sources.
    subjects,
    subjectsState,
    subjectId,
    source,
    /** One subject at a time: choosing another replaces it, choosing it again turns it off (VV-0361-POLICY-023). */
    chooseSubject: (id: string) => { setNotice(""); setSubjectId((current) => (current === id ? null : id)); },
    removeSubject: () => setSubjectId(null),
    removeSource: () => setSource(null),
    /** Open book: the gallery with that subject's book (from the subject page). */
    showBook: (id: string) => { setNotice(""); setSource(null); setSubjectId(id); setViewer(null); },
    /** Everything from this source (subject page, viewer): that source's items, without a Subject filter. */
    showSource: (key: string, label: string) => { setNotice(""); setSubjectId(null); setSource({ key, label }); setViewer(null); },
    /** A tile's subject chips: the row's marks, or the books the viewer read after a change in this session. */
    whoOf: (item: GalleryItem) => (whoMarks.has(item.id) ? tileWhoText(subjectsState, (whoMarks.get(item.id) ?? []).slice(0, 3), Math.max(0, (whoMarks.get(item.id) ?? []).length - 3)) : tileWhoText(subjectsState, item.sb_who, item.sb_who_more ?? 0)),
    markWho: (itemId: string, ids: string[]) => setWhoMarks((current) => new Map(current).set(itemId, ids)),
    /** "Summer (ODD YOUTH)" for the filter line, the viewer's top bar and the run line. */
    subjectLabel: (id: string | null) => (id ? labelOf(subjectsState, id) : ""),
    /** A deleted or merged tag leaves the filters. */
    forgetTag: (tagId: string) => {
      setTagIds((current) => current.filter((id) => id !== tagId));
      setAlbumId((current) => (current === tagId ? null : current));
    },
    tagsOf: (item: GalleryItem): string[] => tagMarks.get(item.id) ?? item.sb_tag_ids ?? [],
    tagMoreOf: (item: GalleryItem): number => (tagMarks.has(item.id) ? 0 : item.sb_tag_more ?? 0),
    markTags: (itemId: string, ids: string[]) => setTagMarks((current) => new Map(current).set(itemId, ids)),
    /** Reads the view's chain and its full rows again (after tag runs, moves, and tag changes under a filter). */
    refreshView: () => {
      collection.dropFull();
      setTagMarks(new Map());
      setWhoMarks(new Map());
      setRefreshWanted((value) => value + 1);
    },
    selecting,
    picked,
    toggleSelecting: () => { setSelecting((current) => !current); setPicked(new Set()); },
    togglePick: (itemId: string) => {
      if (!picked.has(itemId) && picked.size >= MAX_SELECTION) { setNotice(`You can pick at most ${groupDigits(MAX_SELECTION)} items.`); return; }
      setPicked((current) => {
        const next = new Set(current);
        if (next.has(itemId)) next.delete(itemId); else next.add(itemId);
        return next;
      });
    },
    clearPicks: () => setPicked(new Set()),
    viewer,
    kindAt,
    ensureIndex,
    openViewer: (index: number) => setViewer({ index, slideshow: false }),
    setViewer,
    closeViewer: () => {
      setViewer(null);
      ensureRange(rangeRef.current[0], rangeRef.current[1]);
    },
    startSlideshow: () => {
      const step = nextSlideshowIndex(-1, total, kindAt);
      if (!step) { setNotice("There are no pictures in this view."); return; }
      if (step.kind === "wait") ensureIndex(step.index);
      setNotice("");
      setViewer({ index: step.index, slideshow: true });
    },
  };
}

export type GalleryState = ReturnType<typeof useGallery>;

export function Gallery({ gallery, visible, initialBucketId, onBucket, onResearch }: {
  initialBucketId: string; onBucket: (id: string) => void; onResearch: (id: string) => void;
  gallery: GalleryState; visible: boolean;
}) {
  const { rows, favourites, captions } = gallery;
  const facial = useFacialFolder(gallery.request);
  // WP-0362: Send to Facial… sends the view without the Event, When and Where filters, so it waits until they are off.
  if (gallery.eventFiltered) facial.begin = async () => gallery.eventNotice(VIEW_RUN_EVENT_TEXT);
  const [drawer, setDrawer] = useState<TagKind | null>(null);
  const [buckets, setBuckets] = useState(!!initialBucketId);
  const [peopleSearch, setPeopleSearch] = useState(false);
  const [groupIds, setGroupIds] = useState<string[]>();
  const [batchIds, setBatchIds] = useState<string[]>();
  const [batchOpen, setBatchOpen] = useState(false);
  const [stillsOpened, setStillsOpened] = useState(false);
  const [stillsOpen, setStillsOpen] = useState(false);
  const [bucketChoices, setBucketChoices] = useState<readonly BucketChoice[]>([]);
  const runs = useTagRuns(gallery.request, gallery.catalogState, (what) => {
    if (what.tagRetired) gallery.forgetTag(what.tagRetired);
    if (what.hidden) gallery.clearPicks();
    void gallery.catalog.refresh();
    void gallery.subjects.refresh();
    gallery.refreshView();
  }, undefined, gallery.subjectsState);
  // WP-0361: a book opened by the Subject filter updates behind the view; its status shares the filter line.
  const book = useBookUpdate(() => { gallery.refreshView(); void gallery.subjects.refresh(); });
  useBookOpen(gallery.subjectId, book);
  // The book's first page may answer the open-sync run id too; the same run is followed once.
  const pageSync = gallery.status.syncRunId;
  const trackRef = useRef(book.track);
  trackRef.current = book.track;
  useEffect(() => { if (pageSync && gallery.subjectId) trackRef.current(pageSync, "gallery"); }, [pageSync, gallery.subjectId]);
  const inBook = gallery.subjectId !== null;
  const countText = rows.error ? "Could not load items" : rows.loading && rows.total === 0 ? "Loading…" : gallery.countText;
  /** "This view": the backend walks the whole filtered view; the count only words the question. */
  const viewRun = (tagKind: TagKind) => {
    if (gallery.eventFiltered) { gallery.eventNotice(VIEW_RUN_EVENT_TEXT); return; }
    runs.ask({ action: "link", tagKind, target: viewTarget() });
  };
  const viewTarget = (): RunTarget => {
    const exact = exactTotal(gallery.status);
    const seen = Math.max(gallery.status.known, gallery.status.count?.total ?? 0);
    return { kind: "view", count: exact ?? (seen > 0 ? seen : null), plus: exact === null };
  };
  const onSelection = (action: SelectionAction) => {
    const ids = [...gallery.picked];
    if (action === "hide") { void runs.hide(ids); return; }
    if (action === "book_add") { runs.askBook({ book: "book_add", target: { kind: "selection", ids }, subjectId: null, exclude: gallery.subjectId }); return; }
    if (action === "book_remove" || action === "book_hide" || action === "book_show") {
      const bookAction = action === "book_remove" ? "book_remove_added" : action;
      runs.askBook({ book: bookAction, target: { kind: "selection", ids }, subjectId: gallery.subjectId });
      return;
    }
    runs.ask({ action: action === "untag" || action === "album_remove" ? "unlink" : "link", tagKind: action === "album_add" || action === "album_remove" ? "album" : "tag", target: { kind: "selection", ids } });
  };
  const newAlbum = async (name: string): Promise<string | null> => {
    try {
      const made = await defineTag({ tag_id: null, kind: "album", name, expected_rev: 0 });
      gallery.catalog.remember({ tag_id: made.tag_id, kind: made.kind, name: made.name, rev: made.rev });
      void gallery.catalog.refresh();
      return null;
    } catch (error) {
      return toSourcebookError(error).message;
    }
  };
  const galleryRunBusy = runs.running || runs.state.step === "confirm";
  const selectionChanged = (ids: readonly string[]) => ids.length !== gallery.picked.size || ids.some(id => !gallery.picked.has(id));
  const batchButton = <button type="button" aria-expanded={batchOpen} disabled={batchOpen || galleryRunBusy}
    {...faceReadAction("batch-open")} onClick={() => {
      setGroupIds(undefined);
      setPeopleSearch(false);
      setStillsOpen(false);
      if (!batchIds) setBatchIds([...gallery.picked]);
      setBatchOpen(true);
    }}>Face batches</button>;
  return <>
    <div className="sb-strip">
      <div className="sb-seg" role="group" aria-label="Kind">
        {GALLERY_KINDS.map((entry) => <button
          key={entry.kind}
          type="button"
          aria-pressed={gallery.kind === entry.kind}
          data-agent-action-id={entry.actionId}
          data-agent-effect-class="read_only"
          onClick={() => gallery.setKind(entry.kind)}
        >{entry.label}</button>)}
      </div>
      <label className="sb-find">
        <span>Find</span>
        <input
          type="search"
          value={gallery.findText}
          placeholder="title, tag, note, source…"
          aria-label="Find"
          data-agent-action-id={SB_IDS.find}
          data-agent-effect-class="read_only"
          data-agent-input-kind="text"
          onChange={(event) => gallery.setFindText(event.currentTarget.value)}
        />
      </label>
      <button type="button" aria-expanded={peopleSearch} {...faceReadAction("gallery-people")}
        onClick={() => { setBatchOpen(false); setGroupIds(undefined); setStillsOpen(false); setPeopleSearch(current => !current); }}>People</button>
      <SubjectMenu catalog={gallery.subjectsState} active={gallery.subjectId} onChoose={gallery.chooseSubject} onOpen={() => void gallery.subjects.refresh()} />
      {gallery.subjectId && <button type="button" data-agent-action-id="sb-gallery-research" data-agent-effect-class="read_only"
        onClick={() => gallery.subjectId && onResearch(gallery.subjectId)}>View research</button>}
      <TagMenu kind="tag" catalog={gallery.catalogState} active={gallery.tagIds} busy={runs.running} onChoose={gallery.toggleTagFilter} onOpen={() => void gallery.catalog.refresh()}
        onViewRun={() => viewRun("tag")} onManage={() => setDrawer("tag")} />
      <TagMenu kind="album" catalog={gallery.catalogState} active={gallery.albumId ? [gallery.albumId] : []} busy={runs.running} onChoose={gallery.chooseAlbum} onOpen={() => void gallery.catalog.refresh()}
        onViewRun={() => viewRun("album")} onManage={() => setDrawer("album")} onNewAlbum={newAlbum} />
      <EventMenu gallery={gallery} />
      <WhenMenu gallery={gallery} />
      <WhereMenu gallery={gallery} />
      <button type="button" aria-pressed={gallery.selecting} data-agent-action-id={SB_IDS.select} data-agent-effect-class="read_only" onClick={gallery.toggleSelecting}>Select</button>
      {gallery.picked.size > 0 && <button type="button" aria-expanded={!!groupIds} title="Select 3–16 pictures to compare their existing face evidence"
        disabled={runs.running || gallery.picked.size < MIN_GROUP_ITEMS || gallery.picked.size > MAX_GROUP_ITEMS}
        {...faceReadAction("groups-open")} onClick={() => {
          setBatchOpen(false);
          setPeopleSearch(false);
          setStillsOpen(false);
          setGroupIds([...gallery.picked]);
        }}>Review unnamed groups</button>}
      {batchButton}
      <button type="button" aria-expanded={stillsOpen} {...faceReadAction("stills-open")} onClick={() => {
        setGroupIds(undefined);
        setPeopleSearch(false);
        setBatchOpen(false);
        setStillsOpened(true);
        setStillsOpen(current => !current);
      }}>Still analysis</button>
      <button type="button" className="sb-toggle" aria-pressed={buckets} data-agent-action-id="sourcebook.buckets.toggle" data-agent-effect-class="read_only" onClick={() => { if (buckets) onBucket(""); setBuckets(!buckets); }}>Buckets</button>
      <span className="sb-count" role="status" data-testid="sb-gallery-count">{countText}</span>
      <span className="sb-spacer" />
      <label className="sb-size">
        <span>Size</span>
        <input
          type="range"
          min={TILE_SIZE.min}
          max={TILE_SIZE.max}
          step={TILE_SIZE.step}
          value={gallery.tileSize}
          aria-label="Tile size"
          data-agent-action-id={SB_IDS.size}
          data-agent-effect-class="reversible_state_change"
          data-agent-input-kind="text"
          onChange={(event) => gallery.setTileSize(Number(event.currentTarget.value))}
        />
      </label>
      <label className="sb-switch">
        <input
          type="checkbox"
          checked={captions}
          data-agent-action-id={SB_IDS.captions}
          data-agent-effect-class="reversible_state_change"
          onChange={(event) => gallery.setCaptions(event.currentTarget.checked)}
        />
        <span>Captions</span>
      </label>
      <button type="button" data-agent-action-id={SB_IDS.slideshow} data-agent-effect-class="read_only" onClick={gallery.startSlideshow}>▶ Slideshow</button>
      <SendToFacialButton facial={facial} />
    </div>
    {peopleSearch && visible && !gallery.viewer && <GalleryPeopleSearch />}
    <FacialFolderBar facial={facial} />
    {buckets && <BucketBar onSelect={onBucket} initialBucketId={initialBucketId} picked={gallery.picked} subjects={gallery.subjectsState} subjectId={gallery.subjectId}
      busy={galleryRunBusy} onBuckets={setBucketChoices}
      onTag={(ids, bucketLabel) => runs.ask({ action: "link", tagKind: "tag", bucketLabel, target: { kind: "selection", ids } })}
      onChange={() => { gallery.refreshView(); void gallery.subjects.refresh(); }} />}
    {gallery.picked.size > 0
      ? <SelectionBar count={gallery.picked.size} busy={runs.running} onAction={onSelection} onClear={gallery.clearPicks} inBook={inBook} />
      : <FilterLine catalog={gallery.catalogState} tagIds={gallery.tagIds} albumId={gallery.albumId} onRemove={gallery.removeFilter} onClear={gallery.clearFilters} subject={gallery.subjectId ? { id: gallery.subjectId, label: gallery.subjectLabel(gallery.subjectId) } : null} source={gallery.source} onRemoveSubject={gallery.removeSubject} onRemoveSource={gallery.removeSource} book={book} />}
    {groupIds && visible && !gallery.viewer && <FaceGroupReview itemIds={groupIds}
      selectionChanged={selectionChanged(groupIds)} close={() => setGroupIds(undefined)} />}
    {batchIds && <FaceBatchReview itemIds={batchIds} catalog={gallery.catalogState} subjects={gallery.subjectsState} buckets={bucketChoices}
      visible={batchOpen && visible && !gallery.viewer} selectionChanged={selectionChanged(batchIds)} otherRun={galleryRunBusy}
      onChanged={() => { gallery.refreshView(); void gallery.catalog.refresh(); void gallery.subjects.refresh(); }}
      close={() => { setBatchOpen(false); setBatchIds(undefined); }} />}
    {stillsOpened && <FaceStillsPanel visible={stillsOpen && visible && !gallery.viewer} />}
    <BulkRunLine runs={runs} catalog={gallery.catalogState} subjects={gallery.subjectsState} />
    {gallery.eventFiltered && gallery.picked.size === 0 ? <EventFilterLine gallery={gallery} own={!(gallery.tagIds.length || gallery.albumId || gallery.subjectId || gallery.source)} /> : null}
    {inBook && gallery.kind === "hidden" ? <p className="sb-notice sb-muted" data-testid="sb-book-hidden-note">Hidden in the book of {gallery.subjectLabel(gallery.subjectId)}. Open an item for “Show in this book again” or “Show again”.</p> : null}
    {gallery.notice ? <p className="sb-notice" role="status">{gallery.notice}</p> : null}
    {gallery.saveNotice ? <p className="sb-notice" role="alert">{gallery.saveNotice} <button type="button" className="sb-btn-small" data-agent-action-id="sb-gallery-save-notice-close" data-agent-effect-class="read_only" onClick={() => gallery.setSaveNotice("")}>Dismiss</button></p> : null}
    {rows.error ? <p className="sb-notice" role="alert">Could not load the gallery: {rows.error} <button type="button" className="sb-btn-small" data-agent-action-id="sb-gallery-retry" data-agent-effect-class="read_only" onClick={rows.retry}>Retry</button></p> : null}
    <div className="sb-body">
    <div className="sb-grid-host">
      <VirtualCollection<GalleryItem>
        totalCount={rows.total}
        getItem={gallery.itemAt}
        renderItem={(item, index) => <GalleryTile
          item={item}
          index={index}
          captions={captions}
          favourite={favourites.has(item.id)}
          hasNote={gallery.hasNote(item)}
          loader={gallery.loader}
          registry={gallery.registry}
          onOpen={gallery.openViewer}
          tags={tileTagText(gallery.catalogState, gallery.tagsOf(item), gallery.tagMoreOf(item))}
          noteMatch={item.sb_match === "note"}
          selecting={gallery.selecting}
          picked={gallery.picked.has(item.id)}
          onPick={gallery.togglePick}
          who={gallery.whoOf(item)}
          inBook={inBook}
          hiddenEverywhere={gallery.isHidden(item)}
        />}
        renderPlaceholder={(index) => <div className="sb-tile-placeholder" style={{ height: gallery.rowHeight - ROW_GAP }} aria-label={`Loading item ${index + 1}`} />}
        onRangeChange={gallery.onRangeChange}
        estimateSize={gallery.rowHeight}
        measureRows={false}
        height="100%"
        resetKey={gallery.queryKey}
        label="Pictures and videos"
        getItemKey={(item) => item.id}
        columns={gallery.columns}
        enabled={visible}
        loading={rows.loading}
        className="sb-gallery-grid"
        testId="sb-gallery-grid"
        empty="Nothing to show for this choice."
        scrollElementRef={gallery.scrollElementRef}
      />
    </div>
    {drawer ? <TagDrawer
      kind={drawer}
      catalog={gallery.catalogState}
      busy={runs.running}
      onClose={() => setDrawer(null)}
      onRenamed={(entry, answer) => {
        gallery.catalog.remember({ tag_id: answer.tag_id, kind: answer.kind, name: answer.name, rev: answer.rev });
        void gallery.catalog.refresh();
        runs.renamed(entry.tag_id, entry.kind, entry.name, answer.name, answer.rev);
      }}
      onRetire={(entry, into) => void runs.retire(entry, into)}
    /> : null}
    </div>
  </>;
}

/** Places an open filter popover inside the frame that clips it (WP-0360 D2), as Tag ▾ and Subject ▾ do. */
function useFramePopover(open: boolean, anchor: { current: HTMLElement | null }) {
  const ref = useRef<HTMLDivElement>(null);
  const closeRef = useRef<() => void>(() => undefined);
  const [place, setPlace] = useState<PopoverPlace | null>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    const button = anchor.current;
    if (!open || !element || !button) { setPlace(null); return; }
    const view = element.ownerDocument.defaultView;
    const measure = () => {
      const rect = button.getBoundingClientRect();
      const next = placePopover({ left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom }, { width: POP_WIDTH, height: element.scrollHeight }, frameBox(button));
      setPlace((current) => (current && current.left === next.left && current.width === next.width && current.up === next.up && current.maxHeight === next.maxHeight ? current : next));
    };
    measure();
    view?.addEventListener("resize", measure);
    return () => view?.removeEventListener("resize", measure);
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const doc = anchor.current?.ownerDocument;
    if (!doc) return;
    const outside = (event: Event) => { if (!anchor.current?.contains(event.target as Node)) closeRef.current(); };
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape") closeRef.current(); };
    doc.addEventListener("mousedown", outside);
    doc.addEventListener("keydown", escape);
    return () => { doc.removeEventListener("mousedown", outside); doc.removeEventListener("keydown", escape); };
  }, [open]);
  const style = place ? { left: place.left, width: place.width, maxHeight: place.maxHeight, ...(place.up ? { top: "auto", bottom: `calc(100% + ${POP_GAP}px)` } : {}) } : undefined;
  return { ref, style, up: place?.up ?? false, onClose: (close: () => void) => { closeRef.current = close; } };
}

/** Event ▾: confirmed events and events with pictures placed by date, newest first; one at a time. */
function EventMenu({ gallery }: { gallery: GalleryState }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [events, setEvents] = useState<{ rows: EventRowAnswer[]; loaded: boolean; error: string | null }>({ rows: [], loaded: false, error: null });
  const anchor = useRef<HTMLSpanElement>(null);
  const place = useFramePopover(open, anchor);
  place.onClose(() => setOpen(false));
  useEffect(() => {
    if (!open) return;
    let live = true;
    readCalendarPage({ subject_id: gallery.subjectId, show_all: true, today: todayOf(), limit: 100 })
      .then((answer) => { if (live) setEvents({ rows: answer.rows.filter((row) => row.confirm_state === "confirmed" || row.by_date > 0), loaded: true, error: null }); })
      .catch((error) => { if (live) setEvents({ rows: [], loaded: true, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [open, gallery.subjectId]);
  const query = text.trim().toLowerCase();
  const shown = [...events.rows].sort((a, b) => b.earliest_day - a.earliest_day || (a.event_id < b.event_id ? 1 : -1))
    .filter((row) => !query || row.name.toLowerCase().includes(query) || row.other_names.some((name) => name.toLowerCase().includes(query)));
  const active = gallery.eventFilters.event?.id ?? null;
  return <span className="sb-anchor" ref={anchor}>
    <button type="button" className={active ? "sb-menu-on" : undefined} aria-haspopup="true" aria-expanded={open} data-agent-action-id={SB_IDS.galleryFilterEvent} data-agent-effect-class="read_only"
      onClick={() => { if (!open) setText(""); setOpen(!open); }}>Event ▾</button>
    {open ? <div className={`sb-pop${place.up ? " sb-pop-up" : ""}`} ref={place.ref} style={place.style} role="group" aria-label="Event filter" data-testid="sb-gallery-event-menu">
      <input type="search" value={text} placeholder="Filter events…" aria-label="Filter events" data-agent-action-id={SB_IDS.galleryEventSearch} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => setText(event.currentTarget.value)} />
      {events.error ? <p className="sb-pophint" role="alert">Could not read the events: {events.error}</p> : null}
      {shown.length ? <ul className="sb-optlist">
        {shown.map((row) => {
          const on = active === row.event_id;
          return <li key={row.event_id}><button type="button" className="sb-opt" aria-pressed={on} data-agent-action-id={idFor(SB_IDS.galleryEventPick, row.event_id)} data-agent-effect-class="read_only"
            onClick={() => { gallery.chooseEvent(row.event_id, row.name); setOpen(false); }}>
            <span className="sb-optday">{row.precision === "month" ? row.day_text : dayText(row.earliest_day, { weekday: false })}</span><span className="sb-optname">{on ? "✓ " : ""}{row.name}</span><span className="sb-optcount">{groupDigits(row.pictures + row.videos)}</span>
          </button></li>;
        })}
      </ul> : <p className="sb-pophint">{events.loaded ? (query ? "Nothing matches." : "No confirmed event and none with pictures by date yet.") : "Loading…"}</p>}
      <p className="sb-pophint">Confirmed events and events with pictures placed by date. One event at a time.</p>
    </div> : null}
  </span>;
}

/** When ▾: a date range From and To (YYYY-MM-DD) picking pictures by the day of the event they are placed on. */
function WhenMenu({ gallery }: { gallery: GalleryState }) {
  const [open, setOpen] = useState(false);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const place = useFramePopover(open, anchor);
  place.onClose(() => setOpen(false));
  const current = gallery.eventFilters.when;
  const apply = () => {
    const a = dayFromText(from);
    const b = dayFromText(to || from);
    if (a === null || b === null) { setProblem("Write the days as 2025-11-01."); return; }
    if (b < a) { setProblem("The last day comes before the first."); return; }
    gallery.setWhen({ from: a, to: b });
    setOpen(false);
  };
  return <span className="sb-anchor" ref={anchor}>
    <button type="button" className={current ? "sb-menu-on" : undefined} aria-haspopup="true" aria-expanded={open} data-agent-action-id={SB_IDS.galleryFilterWhen} data-agent-effect-class="read_only"
      onClick={() => { if (!open) { setFrom(current ? isoDay(current.from) : ""); setTo(current ? isoDay(current.to) : ""); setProblem(null); } setOpen(!open); }}>When ▾</button>
    {open ? <div className={`sb-pop${place.up ? " sb-pop-up" : ""}`} ref={place.ref} style={place.style} role="group" aria-label="When filter" data-testid="sb-gallery-when-menu">
      <div className="sb-poprow sb-poprow-dates">
        <label>From <input type="text" value={from} placeholder="2025-11-01" spellCheck={false} data-agent-action-id={SB_IDS.galleryWhenFrom} data-agent-effect-class="read_only" data-agent-input-kind="text" onChange={(event) => setFrom(event.currentTarget.value)} /></label>
        <label>To <input type="text" value={to} placeholder="2025-12-31" spellCheck={false} data-agent-action-id={SB_IDS.galleryWhenTo} data-agent-effect-class="read_only" data-agent-input-kind="text" onChange={(event) => setTo(event.currentTarget.value)} /></label>
      </div>
      <div className="sb-poprow sb-poprow-when">
        <button type="button" className="btn-primary" data-agent-action-id={SB_IDS.galleryWhenApply} data-agent-effect-class="read_only" onClick={apply}>Apply</button>
        <button type="button" data-agent-action-id={SB_IDS.galleryWhenClear} data-agent-effect-class="read_only" onClick={() => { gallery.setWhen(null); setOpen(false); }}>Clear</button>
      </div>
      {problem ? <p className="sb-pophint" role="alert">{problem}</p> : null}
      <p className="sb-pophint">{WHEN_WHERE_HINT}</p>
    </div> : null}
  </span>;
}

/** Where ▾: a place matched against the venues and cities of the events pictures are placed on. */
function WhereMenu({ gallery }: { gallery: GalleryState }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const anchor = useRef<HTMLSpanElement>(null);
  const place = useFramePopover(open, anchor);
  place.onClose(() => setOpen(false));
  const current = gallery.eventFilters.place;
  const apply = () => { gallery.setPlace(text.slice(0, 120)); setOpen(false); };
  return <span className="sb-anchor" ref={anchor}>
    <button type="button" className={current ? "sb-menu-on" : undefined} aria-haspopup="true" aria-expanded={open} data-agent-action-id={SB_IDS.galleryFilterWhere} data-agent-effect-class="read_only"
      onClick={() => { if (!open) setText(current ?? ""); setOpen(!open); }}>Where ▾</button>
    {open ? <div className={`sb-pop${place.up ? " sb-pop-up" : ""}`} ref={place.ref} style={place.style} role="group" aria-label="Where filter" data-testid="sb-gallery-where-menu">
      <input type="text" value={text} maxLength={120} placeholder="Seoul, KSPO Dome…" aria-label="Place" spellCheck={false} data-agent-action-id={SB_IDS.galleryWherePlace} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => setText(event.currentTarget.value)} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); apply(); } }} />
      <div className="sb-poprow">
        <button type="button" className="btn-primary" disabled={!text.trim()} data-agent-action-id={SB_IDS.galleryWhereApply} data-agent-effect-class="read_only" onClick={apply}>Apply</button>
        <button type="button" data-agent-action-id={SB_IDS.galleryWhereClear} data-agent-effect-class="read_only" onClick={() => { gallery.setPlace(null); setOpen(false); }}>Clear</button>
      </div>
      <p className="sb-pophint">{WHEN_WHERE_HINT}</p>
    </div> : null}
  </span>;
}

/** The Event, When and Where chips; with no other filter on, the line also holds "Showing:" and Clear filters. */
function EventFilterLine({ gallery, own }: { gallery: GalleryState; own: boolean }) {
  const f = gallery.eventFilters;
  const chips: Array<{ key: string; text: string; removeId: string; onRemove: () => void }> = [
    ...(f.event ? [{ key: "event", text: `Event: ${gallery.filterLabel ?? f.event.name}`, removeId: SB_IDS.galleryEventRemove, onRemove: () => gallery.chooseEvent(f.event!.id, f.event!.name) }] : []),
    ...(f.when ? [{ key: "when", text: `When: ${whenText(f.when)}`, removeId: SB_IDS.galleryWhenRemove, onRemove: () => gallery.setWhen(null) }] : []),
    ...(f.place ? [{ key: "where", text: `Where: ${f.place}`, removeId: SB_IDS.galleryWhereRemove, onRemove: () => gallery.setPlace(null) }] : []),
  ];
  return <div className="sb-fline" data-testid="sb-gallery-event-filter-line">
    {own ? <span className="sb-fline-head">Showing:</span> : null}
    {chips.map((chip, index) => <span key={chip.key} className="sb-fline-item">
      {index > 0 ? <span className="sb-sep" aria-hidden="true">·</span> : null}
      <span className="sb-chip" data-testid={`sb-filter-chip-${chip.key}`}>{chip.text}
        <button type="button" className="sb-chip-x" aria-label={`Remove the filter ${chip.text}`} data-agent-action-id={chip.removeId} data-agent-effect-class="read_only" onClick={chip.onRemove}>×</button>
      </span>
    </span>)}
    {own ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.filtersClear} data-agent-effect-class="read_only" onClick={gallery.clearFilters}>Clear filters</button> : null}
    {f.when || f.place ? <span className="sb-muted">{WHEN_WHERE_HINT}</span> : null}
  </div>;
}
