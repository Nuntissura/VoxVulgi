import test from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { Virtualizer } from "@tanstack/react-virtual";
import { CollectionScrollAdapter } from "../src/lib/collectionScrollAdapter";

function fixture(count = 162_414, estimate = 296, cap = 33_554_428) {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { pretendToBeVisual: true });
  const element = dom.window.document.createElement("div");
  const sizer = dom.window.document.createElement("div");
  const layer = dom.window.document.createElement("div");
  element.append(sizer); sizer.append(layer); dom.window.document.body.append(element);
  let viewport = 600;
  let top = 0;
  const observers = new Set<() => void>();
  class Observer {
    constructor(private callback: () => void) {}
    observe(target: Element) {
      assert.ok(target instanceof dom.window.HTMLElement, "ResizeObserver receives the actual DOM node");
      assert.equal(target, element);
      observers.add(this.callback);
    }
    disconnect() { observers.delete(this.callback); }
  }
  Object.defineProperty(dom.window, "ResizeObserver", { value: Observer });
  Object.defineProperties(element, {
    clientHeight: { get: () => viewport }, clientWidth: { get: () => 480 },
    scrollHeight: { get: () => Math.max(viewport, Math.min(cap, Number.parseFloat(sizer.style.height) || 0)) },
    scrollTop: { get: () => top, set: (value: number) => { top = Math.round(Math.max(0, Math.min(element.scrollHeight - viewport, value))); } },
  });
  element.scrollTo = options => { element.scrollTop = typeof options === "object" ? options.top ?? top : options; };
  const adapter = new CollectionScrollAdapter();
  adapter.attach(element); adapter.sizer = sizer; adapter.layer = layer;
  const virtualizer = new Virtualizer<HTMLDivElement, HTMLDivElement>({
    count, getScrollElement: () => adapter.virtualElement, estimateSize: () => estimate, overscan: 5,
    anchorTo: "end", observeElementRect: adapter.observeElementRect,
    observeElementOffset: adapter.observeElementOffset, scrollToFn: adapter.scrollToFn,
    onChange: instance => adapter.commit(instance.getVirtualItems()[0]?.start ?? 0),
  });
  adapter.setSizeReader(() => virtualizer.getTotalSize());
  sizer.style.height = `${virtualizer.getTotalSize()}px`;
  const cleanup = virtualizer._didMount();
  virtualizer._willUpdate();
  adapter.commit(virtualizer.getVirtualItems()[0]?.start ?? 0);
  return {
    adapter, virtualizer, element, sizer, layer,
    nativeScroll: (ratio: number) => { element.scrollTop = ratio * (element.scrollHeight - viewport); element.dispatchEvent(new dom.window.Event("scroll")); },
    movePixels: (pixels: number) => { element.scrollTop += pixels; element.dispatchEvent(new dom.window.Event("scroll")); },
    resize: (height: number) => { viewport = height; element.scrollTop = top; for (const notify of observers) notify(); },
    close: () => { cleanup(); dom.window.close(); },
  };
}

test("native thumb reaches first, middle and final rows beyond the browser pixel ceiling", () => {
  const f = fixture();
  try {
    assert.equal(f.virtualizer.getTotalSize(), 48_074_544);
    assert.equal(f.element.scrollHeight, 33_554_428);
    assert.equal(f.adapter.virtualElement?.scrollHeight, 48_074_544);
    for (const ratio of [0, 0.5, 1]) {
      f.nativeScroll(ratio);
      const rows = f.virtualizer.getVirtualItems();
      assert.ok(rows.length < 30, "rendered range stays bounded");
      if (ratio === 0) assert.equal(rows[0].index, 0);
      if (ratio === 0.5) assert.ok(rows.some(row => row.index === 81_207));
      if (ratio === 1) assert.equal(rows.at(-1)?.index, 162_413);
      const layerTop = Number(f.layer.style.transform.match(/translateY\((.*)px\)/)?.[1]);
      assert.ok(Number.isFinite(layerTop));
      assert.ok(Math.abs(layerTop) < f.element.scrollHeight);
      assert.ok(rows.at(-1)!.end - rows[0].start < 10_000, "row CSS positions are relative to the visible window");
    }
    assert.equal(f.virtualizer.isAtEnd(), true);
  } finally { f.close(); }
});

test("within-row native pixels reposition the layer even without a virtual-range change", () => {
  const f = fixture();
  try {
    f.nativeScroll(0.5);
    const first = f.virtualizer.getVirtualItems()[0].index;
    const before = f.layer.style.transform;
    const offset = f.virtualizer.scrollOffset!;
    f.movePixels(1);
    assert.equal(f.virtualizer.getVirtualItems()[0].index, first);
    assert.notEqual(f.layer.style.transform, before);
    assert.ok(f.virtualizer.scrollOffset! > offset + 1);
  } finally { f.close(); }
});

test("dynamic measurements preserve the logical anchor and the end beyond the native ceiling", () => {
  const f = fixture();
  try {
    f.nativeScroll(0.5);
    const anchor = f.virtualizer.getVirtualItemForOffset(f.virtualizer.scrollOffset!)!;
    const within = f.virtualizer.scrollOffset! - anchor.start;
    f.virtualizer.resizeItem(anchor.index - 1, 600);
    const after = f.virtualizer.getVirtualItemForOffset(f.virtualizer.scrollOffset!)!;
    assert.equal(after.index, anchor.index);
    assert.ok(Math.abs((f.virtualizer.scrollOffset! - after.start) - within) < 0.01);
    f.nativeScroll(1);
    f.virtualizer.resizeItem(162_413, 900);
    assert.equal(f.virtualizer.isAtEnd(), true);
    assert.equal(f.virtualizer.getVirtualItems().at(-1)?.index, 162_413);
    assert.ok(Math.abs(f.adapter.readOffset() - (f.virtualizer.getTotalSize() - 600)) < 0.01);
  } finally { f.close(); }
});

test("viewport changes and query shrink retain reachable end and reset correctly", () => {
  const f = fixture();
  try {
    f.nativeScroll(1);
    f.resize(420);
    assert.equal(f.virtualizer.isAtEnd(), true);
    assert.equal(f.virtualizer.getVirtualItems().at(-1)?.index, 162_413);
    f.virtualizer.setOptions({ ...f.virtualizer.options, count: 3, estimateSize: () => 100 });
    f.virtualizer._willUpdate();
    f.virtualizer.scrollToOffset(0);
    f.virtualizer.measure();
    f.adapter.commit(0);
    assert.equal(f.element.scrollTop, 0);
    assert.equal(f.virtualizer.scrollOffset, 0);
    assert.ok(f.virtualizer.getVirtualItems().every(row => row.index < 3));
  } finally { f.close(); }
});

test("ordinary under-ceiling lists retain one-to-one native scrolling and row measurement", () => {
  const f = fixture(100, 100);
  try {
    f.element.scrollTop = 1234;
    f.movePixels(0);
    assert.equal(f.virtualizer.scrollOffset, 1234);
    f.virtualizer.scrollToOffset(2468);
    assert.equal(f.element.scrollTop, 2468);
    assert.equal(f.virtualizer.scrollOffset, 2468);
    f.virtualizer.resizeItem(0, 150);
    assert.equal(f.element.scrollTop, 2518);
  } finally { f.close(); }
});

test("changes below the viewport and middle viewport resizing keep the same logical position", () => {
  const f = fixture();
  try {
    f.nativeScroll(0.5);
    const offset = f.virtualizer.scrollOffset!;
    const anchor = f.virtualizer.getVirtualItemForOffset(offset)!;
    f.virtualizer.resizeItem(anchor.index + 100, 900);
    assert.equal(f.virtualizer.scrollOffset, offset);
    assert.equal(f.adapter.readOffset(), offset);
    f.resize(420);
    assert.equal(f.virtualizer.scrollOffset, offset);
    assert.equal(f.virtualizer.getVirtualItemForOffset(offset)?.index, anchor.index);
  } finally { f.close(); }
});

test("crossing the native height ceiling in either direction keeps the same row anchor", () => {
  const f = fixture(90, 100, 10_000);
  try {
    f.nativeScroll(0.5);
    const anchor = f.virtualizer.getVirtualItemForOffset(f.virtualizer.scrollOffset!)!;
    const within = f.virtualizer.scrollOffset! - anchor.start;
    for (const size of [2100, 100]) {
      f.virtualizer.resizeItem(0, size);
      const current = f.virtualizer.getVirtualItemForOffset(f.virtualizer.scrollOffset!)!;
      assert.equal(current.index, anchor.index);
      assert.ok(Math.abs(f.virtualizer.scrollOffset! - current.start - within) < 0.01);
      assert.equal(f.element.scrollHeight, Math.min(f.virtualizer.getTotalSize(), 10_000));
    }
    assert.equal(f.element.scrollTop, f.virtualizer.scrollOffset);
    assert.equal(f.adapter.virtualElement?.ownerDocument, f.element.ownerDocument);
    assert.doesNotThrow(() => f.adapter.virtualElement?.getBoundingClientRect());
    let events = 0;
    const listener = () => { events += 1; };
    f.adapter.virtualElement?.addEventListener("test", listener);
    f.element.dispatchEvent(new f.element.ownerDocument.defaultView!.Event("test"));
    f.adapter.virtualElement?.removeEventListener("test", listener);
    f.element.dispatchEvent(new f.element.ownerDocument.defaultView!.Event("test"));
    assert.equal(events, 1);
  } finally { f.close(); }
});
