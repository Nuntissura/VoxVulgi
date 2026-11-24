import type { Rect, Virtualizer } from "@tanstack/react-virtual";

type CollectionVirtualizer = Virtualizer<HTMLDivElement, HTMLDivElement>;
type OffsetObserver = (offset: number, scrolling: boolean) => void;
type Geometry = { logicalHeight: number; viewport: number; physicalMax: number };

const maximum = (geometry: Geometry) => Math.max(0, geometry.logicalHeight - geometry.viewport);
const clamp = (value: number, max: number) => Math.max(0, Math.min(max, value));

// TanStack receives logical pixels for BOTH offsets and scrollHeight. Native scrolling
// uses the actual DOM range (including browser height clipping). Rows retain their
// measured heights and render relative to the first row, never at enormous CSS offsets.
export class CollectionScrollAdapter {
  element: HTMLDivElement | null = null;
  virtualElement: HTMLDivElement | null = null;
  sizer: HTMLDivElement | null = null;
  layer: HTMLDivElement | null = null;
  firstRowStart = 0;
  private getLogicalHeight = () => 0;
  private geometry: Geometry = { logicalHeight: 0, viewport: 0, physicalMax: 0 };
  private exactWrite: { physical: number; logical: number } | null = null;
  private observedOffset = 0;
  private observer: OffsetObserver | null = null;

  attach(element: HTMLDivElement | null) {
    if (element === this.element) return;
    this.element = element;
    this.exactWrite = null;
    this.observedOffset = 0;
    this.geometry = { logicalHeight: 0, viewport: 0, physicalMax: 0 };
    this.virtualElement = element ? new Proxy(element, {
      get: (target, property) => {
        if (property === "scrollHeight") return Math.max(target.clientHeight, this.getLogicalHeight());
        if (property === "scrollTop") return this.readOffset();
        if (property === "scrollTo") return (options: ScrollToOptions) => this.writeOffset(options.top ?? this.readOffset(), options.behavior);
        const value: unknown = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
      set: (target, property, value) => {
        if (property === "scrollTop") { this.writeOffset(Number(value)); return true; }
        return Reflect.set(target, property, value, target);
      },
    }) : null;
  }

  setSizeReader(reader: () => number) { this.getLogicalHeight = reader; }

  private measureGeometry() {
    const element = this.element;
    if (!element) return;
    const logicalHeight = Math.max(0, this.getLogicalHeight());
    if (this.sizer) this.sizer.style.height = `${logicalHeight}px`;
    this.geometry = {
      logicalHeight,
      viewport: element.clientHeight,
      physicalMax: Math.max(0, element.scrollHeight - element.clientHeight),
    };
  }

  readOffset() {
    const physical = this.element?.scrollTop ?? 0;
    if (this.exactWrite && Math.abs(this.exactWrite.physical - physical) < 0.001) return this.exactWrite.logical;
    this.exactWrite = null;
    return this.geometry.physicalMax > 0 ? clamp(physical, this.geometry.physicalMax) * maximum(this.geometry) / this.geometry.physicalMax : 0;
  }

  positionLayer() {
    if (this.layer && this.element) {
      this.layer.style.transform = `translateY(${this.firstRowStart - this.readOffset() + this.element.scrollTop}px)`;
    }
  }

  private writeOffset(offset: number, behavior: ScrollBehavior = "auto", notify = true) {
    const element = this.element;
    if (!element) return;
    this.measureGeometry();
    const logical = clamp(offset, maximum(this.geometry));
    const physical = maximum(this.geometry) > 0 ? logical * this.geometry.physicalMax / maximum(this.geometry) : 0;
    this.exactWrite = null;
    element.scrollTo({ top: physical, behavior });
    const actual = element.scrollTop;
    if (behavior !== "smooth" && Math.abs(actual - physical) <= 1.5) this.exactWrite = { physical: actual, logical };
    this.observedOffset = this.readOffset();
    if (notify) this.observer?.(this.observedOffset, false);
    this.positionLayer();
  }

  commit(firstRowStart: number) {
    this.firstRowStart = firstRowStart;
    const previous = this.geometry;
    const changedViewport = previous.viewport > 0 && previous.viewport !== this.element?.clientHeight;
    const atEnd = maximum(previous) > 0 && this.observedOffset >= maximum(previous) - 1.5;
    const logical = changedViewport ? this.observedOffset : this.readOffset();
    this.measureGeometry();
    if (previous.logicalHeight !== this.geometry.logicalHeight || previous.viewport !== this.geometry.viewport || previous.physicalMax !== this.geometry.physicalMax) {
      this.writeOffset(changedViewport && atEnd ? maximum(this.geometry) : logical);
    } else {
      this.positionLayer();
    }
  }

  scrollToFn = (offset: number, options: { adjustments?: number; behavior?: ScrollBehavior }, _instance: CollectionVirtualizer) => {
    this.writeOffset(offset + (options.adjustments ?? 0), options.behavior);
  };

  observeElementRect = (_instance: CollectionVirtualizer, callback: (rect: Rect) => void) => {
    const element = this.element;
    if (!element) return;
    const measure = () => {
      const previous = this.geometry;
      const changedViewport = previous.viewport > 0 && previous.viewport !== element.clientHeight;
      const atEnd = maximum(previous) > 0 && this.observedOffset >= maximum(previous) - 1.5;
      const logical = changedViewport ? this.observedOffset : this.readOffset();
      this.measureGeometry();
      const geometryChanged = previous.logicalHeight !== this.geometry.logicalHeight || previous.viewport !== this.geometry.viewport || previous.physicalMax !== this.geometry.physicalMax;
      if (geometryChanged) this.writeOffset(changedViewport && atEnd ? maximum(this.geometry) : logical, "auto", false);
      callback({ width: element.clientWidth, height: element.clientHeight });
      if (geometryChanged) this.observer?.(this.readOffset(), false);
      this.positionLayer();
    };
    measure();
    const Observer = element.ownerDocument.defaultView?.ResizeObserver;
    if (!Observer) return;
    const observer = new Observer(measure);
    observer.observe(element);
    return () => observer.disconnect();
  };

  observeElementOffset = (instance: CollectionVirtualizer, callback: OffsetObserver) => {
    const element = this.element;
    const win = element?.ownerDocument.defaultView;
    if (!element || !win) return;
    this.observer = callback;
    let timer: number | undefined;
    const notify = (scrolling: boolean) => {
      this.observedOffset = this.readOffset();
      callback(this.observedOffset, scrolling);
      this.positionLayer();
    };
    const onScroll = () => {
      notify(true);
      win.clearTimeout(timer);
      timer = win.setTimeout(() => notify(false), instance.options.isScrollingResetDelay);
    };
    element.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      win.clearTimeout(timer);
      element.removeEventListener("scroll", onScroll);
      if (this.observer === callback) this.observer = null;
    };
  };
}
