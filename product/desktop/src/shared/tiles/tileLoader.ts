import { fnv1a32, tileBase, tileUrl, type TilePriority } from "./tileUrl";
import { galleryTiles } from "./tilesSettled";

export type TileOutcome = { state: "loaded"; url: string } | { state: "no_preview" } | { state: "failed" };
export type TileRequest = { itemId: string; mediaPath: string; priority: TilePriority; display: boolean };
export type TileHandle = { release: () => void };

type TileResponse = { status: number; blob: () => Promise<Blob>; headers?: { get: (name: string) => string | null } };
export type TileLoaderDeps = {
  fetch: (url: string, init: { signal: AbortSignal }) => Promise<TileResponse>;
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
  now: () => number;
  setTimer: (run: () => void, ms: number) => unknown;
  clearTimer: (timer: unknown) => void;
  isSettled: () => boolean;
  base: () => string;
};

export const TILE_LOADER_LIMITS = {
  maxInFlight: 8,
  mountDelayMs: 120,
  aheadPerSecond: 5,
  lruSize: 600,
  failedMemory: 5_000,
  retryBaseMs: 250,
  retryMaxMs: 2_000,
  maxRetries: 5,
} as const;

type Waiter = { deliver: (outcome: TileOutcome) => void; display: boolean; heldKey: string | null; done: boolean };
type Job = {
  key: string;
  request: TileRequest;
  priority: TilePriority;
  waiters: Set<Waiter>;
  phase: "mount" | "queued" | "running" | "retry";
  timer: unknown;
  controller: AbortController | null;
  retries: number;
};

/** Tiles become same-origin blob URLs: at most 8 fetches, view before ahead, ahead only while settled. */
export function createTileLoader(deps: TileLoaderDeps) {
  const limits = TILE_LOADER_LIMITS;
  const cache = new Map<string, { url: string; displayed: number }>();
  // Tiles whose generation failed (404 with X-VV-Tile: failed) for this item and media path (the `v` key).
  // They are not asked for again in this session; a new media path gives a new key and a new try.
  const failedGeneration = new Set<string>();
  const jobs = new Map<string, Job>();
  const viewQueue: Job[] = [];
  const aheadQueue: Job[] = [];
  const aheadStarts: number[] = [];
  let aheadTimer: unknown = null;
  let inFlight = 0;

  const trim = () => {
    for (const [key, entry] of cache) {
      if (cache.size <= limits.lruSize) return;
      if (entry.displayed > 0) continue;
      cache.delete(key);
      deps.revokeObjectURL(entry.url);
    }
  };
  const hold = (waiter: Waiter, key: string) => {
    const entry = cache.get(key);
    if (!entry || !waiter.display) return;
    entry.displayed += 1;
    waiter.heldKey = key;
  };
  const releaseHold = (waiter: Waiter) => {
    const entry = waiter.heldKey ? cache.get(waiter.heldKey) : undefined;
    waiter.heldKey = null;
    if (!entry) return;
    entry.displayed = Math.max(0, entry.displayed - 1);
    trim();
  };
  const unqueue = (job: Job) => {
    for (const queue of [viewQueue, aheadQueue]) {
      const index = queue.indexOf(job);
      if (index >= 0) queue.splice(index, 1);
    }
  };
  const enqueue = (job: Job) => {
    job.timer = null;
    job.phase = "queued";
    (job.priority === "view" ? viewQueue : aheadQueue).push(job);
    pump();
  };
  const finish = (job: Job, outcome: TileOutcome) => {
    jobs.delete(job.key);
    if (outcome.state === "loaded") {
      cache.set(job.key, { url: outcome.url, displayed: 0 });
    }
    for (const waiter of job.waiters) {
      waiter.done = true;
      if (outcome.state === "loaded") hold(waiter, job.key);
      waiter.deliver(outcome);
    }
    trim();
  };
  const rememberFailed = (key: string) => {
    failedGeneration.delete(key);
    failedGeneration.add(key);
    for (const oldest of failedGeneration) {
      if (failedGeneration.size <= limits.failedMemory) break;
      failedGeneration.delete(oldest);
    }
  };
  const retryLater = (job: Job) => {
    if (job.retries >= limits.maxRetries) {
      finish(job, { state: "failed" });
      return;
    }
    const delay = Math.min(limits.retryMaxMs, limits.retryBaseMs * 2 ** job.retries);
    job.retries += 1;
    job.phase = "retry";
    job.timer = deps.setTimer(() => enqueue(job), delay);
  };
  const start = (job: Job) => {
    const controller = new AbortController();
    job.phase = "running";
    job.controller = controller;
    inFlight += 1;
    const current = () => !controller.signal.aborted && jobs.get(job.key) === job;
    deps.fetch(tileUrl(job.request.itemId, job.request.mediaPath, job.priority, deps.base()), { signal: controller.signal })
      .then(async (response) => {
        if (!current()) return;
        if (response.status === 200) {
          const blob = await response.blob();
          if (current()) finish(job, { state: "loaded", url: deps.createObjectURL(blob) });
        } else if (response.status === 404) {
          if (response.headers?.get("X-VV-Tile") === "failed") rememberFailed(job.key);
          finish(job, { state: "no_preview" });
        } else if (response.status === 503) {
          retryLater(job);
        } else {
          finish(job, { state: "failed" });
        }
      })
      .catch(() => { if (current()) finish(job, { state: "failed" }); })
      .finally(() => {
        job.controller = null;
        inFlight -= 1;
        pump();
      });
  };
  const nextAhead = (): Job | null => {
    if (!aheadQueue.length || !deps.isSettled()) return null;
    const now = deps.now();
    while (aheadStarts.length && now - aheadStarts[0] >= 1_000) aheadStarts.shift();
    if (aheadStarts.length >= limits.aheadPerSecond) {
      if (aheadTimer === null) {
        aheadTimer = deps.setTimer(() => { aheadTimer = null; pump(); }, Math.max(1, 1_000 - (now - aheadStarts[0])));
      }
      return null;
    }
    aheadStarts.push(now);
    return aheadQueue.shift() ?? null;
  };
  function pump() {
    while (inFlight < limits.maxInFlight) {
      const job = viewQueue.shift() ?? nextAhead();
      if (!job) return;
      start(job);
    }
  }
  const cancel = (job: Job) => {
    jobs.delete(job.key);
    if (job.timer !== null) deps.clearTimer(job.timer);
    job.timer = null;
    unqueue(job);
    job.controller?.abort();
  };

  return {
    request(request: TileRequest, deliver: (outcome: TileOutcome) => void): TileHandle {
      const key = `${request.itemId}:${fnv1a32(request.mediaPath)}`;
      const waiter: Waiter = { deliver, display: request.display, heldKey: null, done: false };
      const cached = cache.get(key);
      if (cached) {
        cache.delete(key);
        cache.set(key, cached);
        waiter.done = true;
        hold(waiter, key);
        deliver({ state: "loaded", url: cached.url });
        return { release: () => releaseHold(waiter) };
      }
      if (failedGeneration.has(key)) {
        waiter.done = true;
        deliver({ state: "no_preview" });
        return { release: () => undefined };
      }
      let job = jobs.get(key);
      if (!job) {
        job = { key, request, priority: request.priority, waiters: new Set(), phase: "mount", timer: null, controller: null, retries: 0 };
        jobs.set(key, job);
        const created = job;
        if (request.priority === "view") created.timer = deps.setTimer(() => enqueue(created), limits.mountDelayMs);
        else enqueue(created);
      } else if (request.priority === "view" && job.priority === "ahead" && job.phase === "queued") {
        const upgraded = job;
        unqueue(upgraded);
        upgraded.priority = "view";
        upgraded.phase = "mount";
        upgraded.timer = deps.setTimer(() => enqueue(upgraded), limits.mountDelayMs);
      } else if (request.priority === "view") {
        job.priority = "view";
      }
      const owner = job;
      owner.waiters.add(waiter);
      return {
        release: () => {
          if (waiter.done) {
            releaseHold(waiter);
            return;
          }
          owner.waiters.delete(waiter);
          if (owner.waiters.size === 0 && jobs.get(owner.key) === owner) cancel(owner);
        },
      };
    },
    /** Called when the settled state changes so ahead tiles can start. */
    pump,
    stats: () => ({ inFlight, queuedView: viewQueue.length, queuedAhead: aheadQueue.length, cached: cache.size, jobs: jobs.size, failed: failedGeneration.size }),
  };
}

export type TileLoader = ReturnType<typeof createTileLoader>;

let galleryLoader: TileLoader | null = null;

export function galleryTileLoader(): TileLoader {
  if (galleryLoader) return galleryLoader;
  const loader = createTileLoader({
    fetch: (url, init) => window.fetch(url, init),
    createObjectURL: (blob) => URL.createObjectURL(blob),
    revokeObjectURL: (url) => URL.revokeObjectURL(url),
    now: () => performance.now(),
    setTimer: (run, ms) => window.setTimeout(run, ms),
    clearTimer: (timer) => window.clearTimeout(timer as number),
    isSettled: () => galleryTiles.summary().settled,
    base: tileBase,
  });
  galleryTiles.subscribe(() => loader.pump());
  galleryLoader = loader;
  return loader;
}
