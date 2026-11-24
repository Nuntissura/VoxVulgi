import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { createDesktopFontScaleStartup, waitForDesktopBootstrapPaint, measureDesktopFontStorage } from "../src/lib/fontScale";

function fixture(raw: string | null = "110", inaccessible = false, readError = false) {
  let paint!: () => void;
  const events: string[] = [];
  const values: number[] = [];
  const create = createDesktopFontScaleStartup({
    afterPaint: () => { events.push("schedule"); return new Promise<void>((resolve) => { paint = resolve; }); },
    acquire: () => { events.push("handle"); if (inaccessible) throw new Error("SecurityError"); return { getItem: (key: string) => { assert.equal(key, "voxvulgi.v1.ui.font_scale_pct"); events.push("get"); if (readError) throw new Error("unavailable"); return raw; } }; },
    apply: (value) => { events.push("apply"); values.push(value); },
    measure: (stage, action) => { events.push(stage + ".start"); try { action(); } finally { events.push(stage + ".end"); } },
  });
  return { create, events, values, paint: () => paint() };
}

test("paint warms only a retained handle; native-ready caller alone reads and applies", async () => {
  const f = fixture(); const lease = f.create();
  assert.deepEqual(f.events, ["schedule"]);
  f.paint(); await Promise.resolve();
  assert.deepEqual(f.events, ["schedule", "acquire.start", "handle", "acquire.end"]);
  assert.equal(await lease.applyWhenReady(), true);
  assert.deepEqual(f.events.slice(4), ["read.start", "get", "read.end", "apply"]);
  assert.deepEqual(f.values, [110]);
});

test("unmounted or failed bootstrap before paint never probes or applies", async () => {
  const f = fixture(); const lease = f.create(); lease.cancel(); f.paint();
  assert.equal(await lease.applyWhenReady(), false);
  assert.deepEqual(f.events, ["schedule"]); assert.deepEqual(f.values, []);
});

test("cancel after warm but before native ready prevents the get and application", async () => {
  const f = fixture(); const lease = f.create(); f.paint(); await Promise.resolve(); lease.cancel();
  assert.equal(await lease.applyWhenReady(), false);
  assert.equal(f.events.includes("get"), false); assert.deepEqual(f.values, []);
});

test("StrictMode replacement shares one frame flight and one storage probe", async () => {
  const f = fixture(); const first = f.create(); first.cancel(); const second = f.create();
  const oldReady = first.applyWhenReady(); const ready = second.applyWhenReady(); f.paint();
  assert.equal(await oldReady, false); assert.equal(await ready, true);
  assert.equal(f.events.filter((x) => x === "schedule").length, 1);
  assert.equal(f.events.filter((x) => x === "handle").length, 1);
  assert.equal(f.events.filter((x) => x === "get").length, 1);
  assert.deepEqual(f.values, [110]);
  assert.equal(await second.applyWhenReady(), true);
  assert.deepEqual(f.values, [110]);
});

test("font values retain original clamp and inaccessible-storage defaults without writes", async () => {
  for (const [raw, expected] of [["90",90],["135",135],["89",90],["136",135],["110.6",111],[null,100],["bad",100],["Infinity",100]] as const) {
    const f = fixture(raw); const lease = f.create(); f.paint(); await lease.applyWhenReady(); assert.deepEqual(f.values, [expected]);
  }
  for (const f of [fixture("110", true), fixture("110", false, true)]) {
    const lease = f.create(); f.paint(); await lease.applyWhenReady(); assert.deepEqual(f.values, [100]);
  }
});

test("main paints bootstrap without a storage read; App gate awaits font preparation", () => {
  const main = readFileSync(new URL("../src/main.tsx", import.meta.url), "utf8");
  const bootstrap = readFileSync(new URL("../src/DesktopBootstrap.tsx", import.meta.url), "utf8");
  const font = readFileSync(new URL("../src/lib/fontScale.ts", import.meta.url), "utf8");
  assert.equal(main.includes("applyStoredDesktopFontScalePct"), false);
  assert.match(bootstrap, /preferencesReady\.then\(\(\) => fontScale\.applyWhenReady\(\)\)/);
  assert.match(bootstrap, /if \(applied && !cancelled\) setStatus\(next\)/);
  assert.match(font, /afterPaint: \(\) => waitForDesktopBootstrapPaint\(\)/);
  assert.match(font, /acquire: \(\) => \(\{ getItem: safeLocalStorageGet \}\),/);
});


function clock() {
  let now = 0; let id = 0; let hidden = false; let painted = false;
  const fallbacks: string[] = [];
  const tasks = new Map<number, { at: number; callback: () => void }>();
  const frames = new Map<number, () => void>();
  const env = {
    now: () => now, painted: () => painted, hidden: () => hidden,
    fallback: (reason: "hidden" | "visible-timeout") => { fallbacks.push(reason); },
    frame: (callback: () => void) => { frames.set(++id, callback); return id; },
    cancelFrame: (key: number) => { frames.delete(key); },
    task: (callback: () => void, delay: number) => { tasks.set(++id, { at: now + delay, callback }); return id; },
    cancelTask: (key: number) => { tasks.delete(key); },
  };
  return { env, fallbacks, hidden: () => { hidden = true; }, painted: () => { painted = true; }, frame: () => { for (const [key, cb] of frames) { frames.delete(key); cb(); } },
    advance: (target: number) => { while (true) { const next = [...tasks].sort((a,b) => a[1].at-b[1].at)[0]; if (!next || next[1].at > target) break; now = next[1].at; tasks.delete(next[0]); next[1].callback(); } now = target; }, pending: () => tasks.size + frames.size };
}

test("visible warmup requires real FCP and a post-frame task", async () => {
  const c = clock(); let ready = false; const pending = waitForDesktopBootstrapPaint(c.env).then(() => { ready = true; });
  c.advance(100); await Promise.resolve(); assert.equal(ready, false);
  c.painted(); c.advance(150); await Promise.resolve(); assert.equal(ready, false);
  c.frame(); c.advance(200); await pending; assert.equal(ready, true); assert.equal(c.pending(), 0);
});

test("hidden and visible no-paint surfaces fall back without making optional appearance fatal", async () => {
  const hidden = clock(); hidden.hidden(); const ready = waitForDesktopBootstrapPaint(hidden.env); hidden.advance(250); await ready; assert.equal(hidden.pending(), 0);
  const visible = clock(); const fallback = waitForDesktopBootstrapPaint(visible.env); visible.advance(2000); await fallback; assert.equal(visible.pending(), 0);
  assert.deepEqual(hidden.fallbacks, ["hidden"]); assert.deepEqual(visible.fallbacks, ["visible-timeout"]);
});

test("paint preparation rejection is handled before apply and storage stays untouched", async () => {
  const start = createDesktopFontScaleStartup({ afterPaint: async () => { throw new Error("paint failed"); }, acquire: () => { assert.fail("no storage access after failed paint"); }, apply: () => { assert.fail("no apply"); }, measure: (_stage, action) => action() });
  await assert.rejects(start().applyWhenReady(), /appearance preparation failed/);
});


test("production diagnostics failure still runs the real action exactly once", () => {
  for (const phase of ["mark", "measure"] as const) {
    let calls = 0;
    const metrics = { mark: () => { if (phase === "mark") throw new Error("unsupported"); return {} as PerformanceMark; }, measure: () => { if (phase === "measure") throw new Error("unsupported"); return {} as PerformanceMeasure; } };
    measureDesktopFontStorage("acquire", () => { calls++; }, metrics);
    assert.equal(calls, 1);
  }
});

test("real action failure is never retried or masked by diagnostics", () => {
  let calls = 0;
  const metrics = { mark: () => { throw new Error("diagnostic"); }, measure: () => { throw new Error("diagnostic"); } };
  assert.throws(() => measureDesktopFontStorage("read", () => { calls++; throw new Error("real action"); }, metrics), /real action/);
  assert.equal(calls, 1);
});
