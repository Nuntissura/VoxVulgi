import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { VirtualCollection } from "../../components/VirtualCollection";
import { UI_PREFERENCES_CHANGED, safeLocalStorageGet, verifiedLocalStorageSet } from "../../lib/persist";
import { usePagedRows } from "../../lib/usePagedRows";
import { readFavourites } from "../../shared/favourites";
import { galleryTileLoader, type TileHandle } from "../../shared/tiles/tileLoader";
import { galleryTiles } from "../../shared/tiles/tilesSettled";
import { FacialFolderBar, SendToFacialButton, useFacialFolder } from "./FacialFolderBar";
import { GalleryTile } from "./GalleryTile";
import { GALLERY_PAGE_SIZE, createGalleryCollection, galleryCountText, galleryRequest, galleryTotalText, isFullRow } from "./galleryCollection";
import {
  CAPTIONS_KEY,
  FIND_DELAY_MS,
  GALLERY_KINDS,
  SB_IDS,
  TILE_SIZE,
  TILE_SIZE_KEY,
  clampTileSize,
  hasTile,
  mediaKind,
  nextSlideshowIndex,
  tileColumns,
  type GalleryItem,
  type GalleryKind,
  type MediaKind,
} from "./galleryModel";

const GRID_GAP = 12;
const ROW_GAP = 14;
const CAPTION_HEIGHT = 38;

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

  useEffect(() => {
    registry.setPage({ mounted: true, visible });
  }, [registry, visible]);
  useEffect(() => () => registry.setPage({ mounted: false, visible: false }), [registry]);

  const favouriteIds = kind === "favourites" ? [...favourites] : [];
  const request = useMemo(() => galleryRequest(kind, query, favouriteIds), [kind, query, favouriteIds.join("\n")]);
  const queryKey = useMemo(() => JSON.stringify(request), [request]);
  const collection = useMemo(() => createGalleryCollection(request), [request]);
  const rows = usePagedRows<GalleryItem>({ queryKey, enabled: visible, pageSize: GALLERY_PAGE_SIZE, loadPage: collection.loadPage });
  const { ensureRange, getItem, total, loading, error, refresh } = rows;
  const status = useSyncExternalStore(collection.subscribe, collection.status);
  // Tiles render from the lean page row at once; the full row replaces it when it arrives (lead decision d1-cold-first-screen).
  const { fullVersion } = status;
  const itemAt = useCallback((index: number): GalleryItem | undefined => {
    const lean = getItem(index);
    return lean ? collection.full(lean.id) ?? lean : undefined;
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
  const countText = rows.error ? "Could not load items" : rows.loading && rows.total === 0 ? "Loading…" : gallery.countText;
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
          placeholder="title, source, uploader…"
          aria-label="Find"
          data-agent-action-id={SB_IDS.find}
          data-agent-effect-class="read_only"
          data-agent-input-kind="text"
          onChange={(event) => gallery.setFindText(event.currentTarget.value)}
        />
      </label>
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
    {gallery.notice ? <p className="sb-notice" role="status">{gallery.notice}</p> : null}
    {gallery.saveNotice ? <p className="sb-notice" role="alert">{gallery.saveNotice} <button type="button" className="sb-btn-small" data-agent-action-id="sb-gallery-save-notice-close" data-agent-effect-class="read_only" onClick={() => gallery.setSaveNotice("")}>Dismiss</button></p> : null}
    {rows.error ? <p className="sb-notice" role="alert">Could not load the gallery: {rows.error} <button type="button" className="sb-btn-small" data-agent-action-id="sb-gallery-retry" data-agent-effect-class="read_only" onClick={rows.retry}>Retry</button></p> : null}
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
  </>;
}
