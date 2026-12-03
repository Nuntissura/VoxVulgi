export type GalleryTileState = "pending" | "loaded" | "no_preview" | "failed";
export type GalleryTilesSummary = {
  mounted: boolean;
  visible_page: boolean;
  settled: boolean;
  visible: number;
  loaded: number;
  no_preview: number;
  failed: number;
  pending: number;
  generation: number;
};

/** Below the bridge's 5 s snapshot re-emit (lib.rs agent_handle_snapshot), so two captures never overlap. */
export const GALLERY_SNAPSHOT_SETTLE_MS = 3_000;

type TileEntry = { element: HTMLElement | null; state: GalleryTileState };
export type GalleryTileHandle = { setState: (state: GalleryTileState) => void; unregister: () => void };

function intersectsGrid(tile: HTMLElement, grid: HTMLElement): boolean {
  const box = tile.getBoundingClientRect();
  const view = grid.getBoundingClientRect();
  return box.width > 0 && box.height > 0 && box.bottom > view.top && box.top < view.bottom && box.right > view.left && box.left < view.right;
}

const sameSummary = (a: GalleryTilesSummary, b: GalleryTilesSummary) =>
  (Object.keys(a) as Array<keyof GalleryTilesSummary>).every((key) => a[key] === b[key]);

/** Which grid tiles are in view and whether each reached a terminal state (WP-0357 settled signal). */
export function createGalleryTilesRegistry(inView: (tile: HTMLElement, grid: HTMLElement) => boolean = intersectsGrid) {
  const tiles = new Map<number, TileEntry>();
  const listeners = new Set<() => void>();
  let nextId = 0;
  let everMounted = false;
  let mounted = false;
  let visiblePage = false;
  let rowsReady = false;
  let generation = 0;
  let grid: HTMLElement | null = null;

  const compute = (): GalleryTilesSummary => {
    const counts = { visible: 0, loaded: 0, no_preview: 0, failed: 0, pending: 0 };
    if (grid) {
      for (const tile of tiles.values()) {
        if (!tile.element || !inView(tile.element, grid)) continue;
        counts.visible += 1;
        counts[tile.state] += 1;
      }
    }
    return { mounted, visible_page: visiblePage, settled: mounted && visiblePage && rowsReady && counts.pending === 0, ...counts, generation };
  };
  let summary = compute();

  const writeGridAttributes = () => {
    if (!grid) return;
    grid.setAttribute("data-tiles-settled", String(summary.settled));
    grid.setAttribute("data-tiles-visible", String(summary.visible));
    grid.setAttribute("data-tiles-loaded", String(summary.loaded));
    grid.setAttribute("data-tiles-no-preview", String(summary.no_preview));
    grid.setAttribute("data-tiles-failed", String(summary.failed));
    grid.setAttribute("data-tiles-pending", String(summary.pending));
    grid.classList.toggle("sb-tiles-settled", summary.settled);
  };

  const update = () => {
    const next = compute();
    if (sameSummary(next, summary)) return;
    summary = next;
    writeGridAttributes();
    for (const listener of [...listeners]) listener();
  };

  return {
    setPage(next: { mounted: boolean; visible: boolean }) {
      everMounted ||= next.mounted;
      mounted = next.mounted;
      visiblePage = next.mounted && next.visible;
      update();
    },
    setRowsReady(ready: boolean) {
      rowsReady = ready;
      update();
    },
    setGrid(element: HTMLElement | null) {
      grid = element;
      writeGridAttributes();
      update();
    },
    /** A filter or scroll change: a new view starts and settled holds only once it is terminal again. */
    viewChanged() {
      generation += 1;
      update();
    },
    register(element: HTMLElement | null): GalleryTileHandle {
      const id = ++nextId;
      tiles.set(id, { element, state: "pending" });
      update();
      return {
        setState(state) {
          const entry = tiles.get(id);
          if (!entry || entry.state === state) return;
          entry.state = state;
          update();
        },
        unregister() {
          if (tiles.delete(id)) update();
        },
      };
    },
    recompute: update,
    summary: () => summary,
    snapshot: (): GalleryTilesSummary | null => (everMounted ? { ...summary } : null),
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

export type GalleryTilesRegistry = ReturnType<typeof createGalleryTilesRegistry>;

export const galleryTiles = createGalleryTilesRegistry();

declare global {
  interface Window {
    __voxVulgiGalleryTiles?: () => GalleryTilesSummary | null;
  }
}

if (typeof window !== "undefined") window.__voxVulgiGalleryTiles = () => galleryTiles.snapshot();

export function isGalleryPageVisible(registry: GalleryTilesRegistry = galleryTiles): boolean {
  return registry.summary().visible_page;
}

/** App.tsx gives the Sourcebook navigation button the `active` class in the same commit that selects the page. */
export const SOURCEBOOK_NAVIGATION_ACTIVE = '[data-agent-action-id="navigation.sourcebook"].active';

/**
 * True while Sourcebook is the visible page, and also while it is the selected page whose lazily loaded
 * code has not mounted yet ("Loading window..."), so a snapshot waits for the page and its tiles.
 */
export function isGalleryPageCurrentOrPending(
  registry: GalleryTilesRegistry = galleryTiles,
  root: Pick<ParentNode, "querySelector"> | null = typeof document === "undefined" ? null : document,
): boolean {
  return isGalleryPageVisible(registry) || root?.querySelector(SOURCEBOOK_NAVIGATION_ACTIVE) != null;
}

/** Resolves true once every visible tile is terminal, false when `timeoutMs` passes first. */
export function waitForGalleryTilesSettled(timeoutMs: number, registry: GalleryTilesRegistry = galleryTiles): Promise<boolean> {
  if (registry.summary().settled) return Promise.resolve(true);
  return new Promise((resolve) => {
    const finish = (settled: boolean) => {
      clearTimeout(timer);
      unsubscribe();
      resolve(settled);
    };
    const unsubscribe = registry.subscribe(() => { if (registry.summary().settled) finish(true); });
    const timer = setTimeout(() => finish(false), Math.max(0, timeoutMs));
  });
}

export function logGallerySnapshotSettle(settled: boolean, startedAtMs: number): void {
  console.log(`[Sourcebook] snapshot tiles settled=${settled} waited_ms=${Math.round(performance.now() - startedAtMs)}`);
}
