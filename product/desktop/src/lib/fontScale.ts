import { safeLocalStorageGet, readLocalStorageBaseline, verifiedLocalStorageSet, refreshUiPreferences } from "./persist";

const STORAGE_KEY = "voxvulgi.v1.ui.font_scale_pct";
const DEFAULT_FONT_SCALE_PCT = 100;
export const MIN_FONT_SCALE_PCT = 90;
export const MAX_FONT_SCALE_PCT = 135;

function clampFontScale(value: number) {
  if (!Number.isFinite(value)) return DEFAULT_FONT_SCALE_PCT;
  return Math.max(MIN_FONT_SCALE_PCT, Math.min(MAX_FONT_SCALE_PCT, Math.round(value)));
}

export function getStoredDesktopFontScalePct() {
  const raw = safeLocalStorageGet(STORAGE_KEY);
  const parsed = raw ? Number(raw) : NaN;
  return clampFontScale(parsed);
}

export function getDesktopFontScaleBaseline() {
  const baseline = readLocalStorageBaseline(STORAGE_KEY);
  const parsed = baseline.value ? Number(baseline.value) : DEFAULT_FONT_SCALE_PCT;
  return {
    value: clampFontScale(parsed),
    available: baseline.available,
    error: baseline.error,
  };
}

export function applyDesktopFontScalePct(fontScalePct: number) {
  const normalized = clampFontScale(fontScalePct);
  if (typeof document !== "undefined") {
    document.documentElement.style.setProperty("--font-scale", String(normalized / 100));
    document.documentElement.setAttribute("data-font-scale-pct", String(normalized));
  }
  return normalized;
}

export function applyStoredDesktopFontScalePct() {
  return applyDesktopFontScalePct(getStoredDesktopFontScalePct());
}

export async function setStoredDesktopFontScalePct(fontScalePct: number) {
  const normalized = applyDesktopFontScalePct(fontScalePct);
  await verifiedLocalStorageSet(STORAGE_KEY, String(normalized));
  return normalized;
}

export async function resetStoredDesktopFontScalePct() {
  await refreshUiPreferences();
  const previous = readLocalStorageBaseline(STORAGE_KEY);
  if (!previous.available) throw new Error("Saved font scale is unavailable.");
  const receipt = await verifiedLocalStorageSet(STORAGE_KEY, String(DEFAULT_FONT_SCALE_PCT), { value: previous.value });
  return { value: applyDesktopFontScalePct(DEFAULT_FONT_SCALE_PCT), previousValue: previous.value, revision: receipt.revision };
}
export async function restoreStoredDesktopFontScalePct(previous: string | null, revision: number) {
  const receipt = await verifiedLocalStorageSet(STORAGE_KEY, previous, { value: String(DEFAULT_FONT_SCALE_PCT), revision });
  return { value: applyDesktopFontScalePct(clampFontScale(previous ? Number(previous) : NaN)), revision: receipt.revision };
}


type FontScaleStartupDependencies = {
  afterPaint: () => Promise<void>;
  acquire: () => Pick<Storage, "getItem">;
  apply: (value: number) => void;
  measure: (stage: "acquire" | "read", action: () => void) => void;
};

/** One hydrated memory reader per document; leases prevent StrictMode duplicate probes. */
export function createDesktopFontScaleStartup(deps: FontScaleStartupDependencies) {
  const owners = new Set<object>();
  let flight: Promise<void> | null = null;
  let storage: Pick<Storage, "getItem"> | null = null;
  let warmed = false;
  let applied = false;
  let failure: unknown = null;
  let value: number | null = null;
  return () => {
    const owner = {};
    owners.add(owner);
    if (!flight) {
      flight = deps.afterPaint().then(() => {
        if (!owners.size) { flight = null; return; }
        deps.measure("acquire", () => {
          try { storage = deps.acquire(); } catch { storage = null; }
        });
        warmed = true;
      }).catch((error: unknown) => { failure = error; });
    }
    const ready = flight;
    return {
      cancel: () => { owners.delete(owner); },
      applyWhenReady: async () => {
        await ready;
        if (!owners.has(owner)) return false;
        if (failure) throw new Error("Startup appearance preparation failed.");
        if (!warmed) return false;
        if (value === null) {
          deps.measure("read", () => {
            let raw: string | null = null;
            try { raw = storage?.getItem(STORAGE_KEY) ?? null; } catch { /* Preserve inaccessible storage. */ }
            value = clampFontScale(raw ? Number(raw) : NaN);
          });
        }
        if (!applied) {
          deps.apply(value ?? DEFAULT_FONT_SCALE_PCT);
          applied = true;
        }
        return true;
      },
    };
  };
}

type BootstrapPaintEnvironment = {
  now: () => number;
  painted: () => boolean;
  hidden: () => boolean;
  frame: (callback: () => void) => number;
  cancelFrame: (id: number) => void;
  task: (callback: () => void, delay: number) => number;
  cancelTask: (id: number) => void;
  fallback?: (reason: "hidden" | "visible-timeout") => void;
};

export function waitForDesktopBootstrapPaint(env: BootstrapPaintEnvironment = {
  now: () => performance.now(),
  painted: () => performance.getEntriesByType("paint").some((entry) => entry.name === "first-contentful-paint"),
  hidden: () => document.visibilityState === "hidden",
  frame: (callback) => window.requestAnimationFrame(callback),
  cancelFrame: (id) => window.cancelAnimationFrame(id),
  task: (callback, delay) => window.setTimeout(callback, delay),
  cancelTask: (id) => window.clearTimeout(id),
  fallback: (reason) => { try { performance.mark(`voxvulgi.startup.font-storage.paint-fallback.${reason}`); } catch { /* Diagnostics never block startup. */ } },
}): Promise<void> {
  return new Promise((resolve) => {
    const started = env.now();
    let settled = false;
    let frameTaskPassed = false;
    let timer = 0;
    let frame = 0;
    let frameTask = 0;
    const finish = () => {
      if (settled) return;
      settled = true;
      env.cancelFrame(frame);
      env.cancelTask(timer);
      env.cancelTask(frameTask);
      resolve();
    };
    const check = () => {
      if (settled) return;
      const elapsed = env.now() - started;
      if (frameTaskPassed && env.painted()) { finish(); return; }
      if ((elapsed >= 250 && env.hidden()) || elapsed >= 2000) {
        try { env.fallback?.(env.hidden() ? "hidden" : "visible-timeout"); } catch { /* Best-effort diagnostic. */ }
        finish(); return;
      }
      timer = env.task(check, 50);
    };
    frame = env.frame(() => {
      // A task after rAF lets the browser paint before a synchronous storage probe.
      frameTask = env.task(() => { frameTaskPassed = true; }, 0);
    });
    timer = env.task(check, 50);
  });
}

export function measureDesktopFontStorage(
  stage: "acquire" | "read",
  action: () => void,
  metrics: Pick<Performance, "mark" | "measure"> = performance,
) {
  const name = `voxvulgi.startup.font-storage.${stage}`;
  try { metrics.mark(`${name}.start`); } catch { /* Missing evidence fails proof, not startup. */ }
  try { action(); } finally {
    try {
      metrics.mark(`${name}.end`);
      metrics.measure(name, `${name}.start`, `${name}.end`);
    } catch { /* Never retry an action when diagnostics fail. */ }
  }
}

const startFontScale = createDesktopFontScaleStartup({
  afterPaint: () => waitForDesktopBootstrapPaint(),
  acquire: () => ({ getItem: safeLocalStorageGet }),
  apply: applyDesktopFontScalePct,
  measure: measureDesktopFontStorage,
});

export const startDesktopFontScalePreparation = () => startFontScale();
