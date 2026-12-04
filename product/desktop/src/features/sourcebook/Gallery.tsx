import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { VirtualCollection } from "../../components/VirtualCollection";
import { UI_PREFERENCES_CHANGED, safeLocalStorageGet, verifiedLocalStorageSet } from "../../lib/persist";
import { usePagedRows } from "../../lib/usePagedRows";
import { readFavourites } from "../../shared/favourites";
import { galleryTileLoader, type TileHandle } from "../../shared/tiles/tileLoader";
import { galleryTiles } from "../../shared/tiles/tilesSettled";
import { BulkRunLine, useTagRuns, type RunTarget } from "./BulkRunLine";
import { FacialFolderBar, SendToFacialButton, useFacialFolder } from "./FacialFolderBar";
import { GalleryTile } from "./GalleryTile";
import { SelectionBar, type SelectionAction } from "./SelectionBar";
import { FilterLine, SubjectMenu, useBookOpen, useBookUpdate } from "./SubjectMenu";
import { TagDrawer, TagMenu } from "./TagMenus";
import { createSubjectCatalog, labelOf, tileWhoText } from "./subjectCatalog";
import { GALLERY_PAGE_SIZE, createGalleryCollection, exactTotal, galleryCountText, galleryRequest, galleryTotalText, isFullRow } from "./galleryCollection";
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
  mediaKind,
  nextSlideshowIndex,
  tileColumns,
  type GalleryItem,
  type GalleryKind,
  type MediaKind,
} from "./galleryModel";
import { MAX_SELECTION, MAX_TAG_FILTERS, defineTag, toSourcebookError, type TagKind } from "./sourcebookApi";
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
  return keepWho ? { ...merged, sb_who: full.sb_who ?? lean.sb_who, sb_who_more: full.sb_who_more ?? lean.sb_who_more, sb_book: full.sb_book ?? lean.sb_book } : merged;
}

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
  const queryKey = useMemo(() => JSON.stringify(request), [request]);
  const collection = useMemo(() => createGalleryCollection(request), [request]);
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
    clearFilters: () => { setTagIds([]); setAlbumId(null); setSubjectId(null); setSource(null); },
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

export function Gallery({ gallery, visible }: { gallery: GalleryState; visible: boolean }) {
  const { rows, favourites, captions } = gallery;
  const facial = useFacialFolder(gallery.request);
  const [drawer, setDrawer] = useState<TagKind | null>(null);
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
      <SubjectMenu catalog={gallery.subjectsState} active={gallery.subjectId} onChoose={gallery.chooseSubject} onOpen={() => void gallery.subjects.refresh()} />
      <TagMenu kind="tag" catalog={gallery.catalogState} active={gallery.tagIds} busy={runs.running} onChoose={gallery.toggleTagFilter} onOpen={() => void gallery.catalog.refresh()}
        onViewRun={() => runs.ask({ action: "link", tagKind: "tag", target: viewTarget() })} onManage={() => setDrawer("tag")} />
      <TagMenu kind="album" catalog={gallery.catalogState} active={gallery.albumId ? [gallery.albumId] : []} busy={runs.running} onChoose={gallery.chooseAlbum} onOpen={() => void gallery.catalog.refresh()}
        onViewRun={() => runs.ask({ action: "link", tagKind: "album", target: viewTarget() })} onManage={() => setDrawer("album")} onNewAlbum={newAlbum} />
      <button type="button" aria-pressed={gallery.selecting} data-agent-action-id={SB_IDS.select} data-agent-effect-class="read_only" onClick={gallery.toggleSelecting}>Select</button>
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
    <FacialFolderBar facial={facial} />
    {gallery.picked.size > 0
      ? <SelectionBar count={gallery.picked.size} busy={runs.running} onAction={onSelection} onClear={gallery.clearPicks} inBook={inBook} />
      : <FilterLine catalog={gallery.catalogState} tagIds={gallery.tagIds} albumId={gallery.albumId} onRemove={gallery.removeFilter} onClear={gallery.clearFilters} subject={gallery.subjectId ? { id: gallery.subjectId, label: gallery.subjectLabel(gallery.subjectId) } : null} source={gallery.source} onRemoveSubject={gallery.removeSubject} onRemoveSource={gallery.removeSource} book={book} />}
    <BulkRunLine runs={runs} catalog={gallery.catalogState} subjects={gallery.subjectsState} />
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
