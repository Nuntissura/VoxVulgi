import test from "node:test";
import assert from "node:assert/strict";
import { observeHeaderChromeBounds } from "../src/lib/useHeaderChromeBounds";

test("header wings follow branding and module groups, never the expanding centre display", () => {
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  const originalObserver = Object.getOwnPropertyDescriptor(globalThis, "ResizeObserver");
  let notify: () => void = () => {};
  const observed: unknown[] = [];
  const frames = new Map<number, FrameRequestCallback>();
  let disconnected = false;
  let nextFrame = 0;
  const sections = [
    { className: "topbar-main", top: 20, bottom: 60 },
    { className: "module-navigation-group", top: 68, bottom: 120 },
    { className: "module-navigation-group", top: 68, bottom: 160 },
    { className: "module-status-screen", top: 65, bottom: 240 },
  ].map((node) => ({ ...node, classList: { contains: (name: string) => name === node.className }, getBoundingClientRect() { return { top: this.top, bottom: this.bottom }; } }));
  const styles = new Map<string, string>();
  const header = {
    getBoundingClientRect: () => ({ top: 10 }),
    querySelectorAll: (selector: string) => sections.filter((section) => selector.split(", ").includes(`.${section.className}`)),
    style: { setProperty: (key: string, value: string) => styles.set(key, value) },
  } as unknown as HTMLElement;
  Object.defineProperty(globalThis, "window", { configurable: true, value: {
    requestAnimationFrame: (callback: FrameRequestCallback) => { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame: (frame: number) => { frames.delete(frame); },
  } });
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class {
    constructor(callback: () => void) { notify = callback; }
    observe(node: unknown) { observed.push(node); }
    disconnect() { disconnected = true; }
  } });
  try {
    const stop = observeHeaderChromeBounds(header);
    assert.equal(observed.length, 3);
    assert.ok(!observed.includes(sections[3]));
    assert.equal(styles.get("--header-base-height"), "158px");
    assert.equal(styles.get("--header-screen-rise"), "52px");
    sections[3].bottom = 700;
    notify(); notify(); notify();
    assert.equal(frames.size, 1);
    const [frameId, frame] = [...frames][0]; frames.delete(frameId); frame(0);
    assert.equal(styles.get("--header-base-height"), "158px");
    assert.equal(styles.get("--header-screen-rise"), "52px");
    sections[0].bottom += 40;
    sections[1].top += 40;
    sections[2].top += 40;
    sections[2].bottom = 200;
    notify();
    const [resizeId, resize] = [...frames][0]; frames.delete(resizeId); resize(0);
    assert.equal(styles.get("--header-base-height"), "198px");
    assert.equal(styles.get("--header-screen-rise"), "92px");
    notify(); stop();
    assert.equal(frames.size, 0);
    assert.equal(disconnected, true);
  } finally {
    if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow); else Reflect.deleteProperty(globalThis, "window");
    if (originalObserver) Object.defineProperty(globalThis, "ResizeObserver", originalObserver); else Reflect.deleteProperty(globalThis, "ResizeObserver");
  }
});
