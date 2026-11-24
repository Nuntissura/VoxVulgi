import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { CollectionScrollAdapter } from "../lib/collectionScrollAdapter";
import "./VirtualCollection.css";

export type VirtualCollectionProps<T> = {
  totalCount: number;
  getItem: (index: number) => T | undefined;
  renderItem: (item: T, index: number) => ReactNode;
  onRangeChange?: (start: number, end: number) => void;
  estimateSize: number;
  measureRows?: boolean;
  height?: CSSProperties["height"];
  resetKey: string;
  label: string;
  getItemKey?: (item: T, index: number) => string | number;
  columns?: number;
  enabled?: boolean;
  loading?: boolean;
  className?: string;
  testId?: string;
  empty?: ReactNode;
  renderPlaceholder?: (index: number) => ReactNode;
  scrollElementRef?: (element: HTMLDivElement | null) => void;
};

export function VirtualCollection<T>({ totalCount, getItem, renderItem, onRangeChange, estimateSize, measureRows = true, height = "min(60vh, 700px)", resetKey, label, getItemKey, columns = 1, enabled = true, loading = false, className = "", testId, empty = "No matching items.", renderPlaceholder, scrollElementRef }: VirtualCollectionProps<T>) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [scrollAdapter] = useState(() => new CollectionScrollAdapter());
  const [viewportLimit, setViewportLimit] = useState<number | null>(null);
  const externalRef = useRef(scrollElementRef);
  externalRef.current = scrollElementRef;
  const assignRef = useCallback((element: HTMLDivElement | null) => {
    scrollRef.current = element;
    scrollAdapter.attach(element);
    externalRef.current?.(element);
  }, [scrollAdapter]);
  const lanes = Math.max(1, Math.floor(columns));
  const count = Math.max(0, Math.floor(totalCount));
  useLayoutEffect(() => {
    const content = scrollRef.current?.closest<HTMLElement>(".content");
    if (!content) return;
    const measure = () => setViewportLimit(content.clientHeight > 0 ? Math.max(1, content.clientHeight - 16) : null);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    return () => observer.disconnect();
  }, [enabled]);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: Math.ceil(count / lanes),
    getScrollElement: () => scrollAdapter.virtualElement,
    observeElementRect: scrollAdapter.observeElementRect,
    observeElementOffset: scrollAdapter.observeElementOffset,
    scrollToFn: scrollAdapter.scrollToFn,
    estimateSize: () => estimateSize,
    overscan: 5,
    anchorTo: "end",
    enabled,
  });
  scrollAdapter.setSizeReader(() => virtualizer.getTotalSize());
  const rows = virtualizer.getVirtualItems();
  const start = rows[0]?.index;
  const end = rows[rows.length - 1]?.index;
  useLayoutEffect(() => {
    virtualizer.scrollToOffset(0);
    virtualizer.measure();
  }, [resetKey, lanes, measureRows, estimateSize, virtualizer]);
  useLayoutEffect(() => { scrollAdapter.commit(rows[0]?.start ?? 0); });
  useEffect(() => {
    if (enabled && start !== undefined && end !== undefined) onRangeChange?.(start * lanes, Math.min(count - 1, (end + 1) * lanes - 1));
  }, [enabled, start, end, lanes, count, onRangeChange]);

  return <div ref={assignRef} className={`virtual-collection ${className}`} style={{ height: count ? height : "auto", maxHeight: count ? Math.min(virtualizer.getTotalSize(), viewportLimit ?? Infinity) : undefined }} role="list" aria-label={label} aria-busy={loading} tabIndex={0} data-testid={testId} data-agent-scroll-region="true" data-total-count={count} data-rendered-count={rows.reduce((sum, row) => sum + Math.min(lanes, count - row.index * lanes), 0)}>
    {count === 0 ? <div role="status" className="virtual-collection-empty">{loading ? "Loading complete list…" : empty}</div> : <div ref={element => { scrollAdapter.sizer = element; }} className="virtual-collection-space" style={{ height: virtualizer.getTotalSize() }}>
      <div ref={element => { scrollAdapter.layer = element; }} className="virtual-collection-layer">
      {rows.map((row) => <div key={row.key} data-index={row.index} ref={measureRows ? virtualizer.measureElement : undefined} className="virtual-collection-row" style={{ transform: `translateY(${row.start - (rows[0]?.start ?? 0)}px)`, height: measureRows ? undefined : estimateSize, gridTemplateColumns: `repeat(${lanes}, minmax(0, 1fr))` }}>
        {Array.from({ length: Math.min(lanes, count - row.index * lanes) }, (_, lane) => {
          const index = row.index * lanes + lane;
          const item = getItem(index);
          return <div key={item === undefined ? `pending-${index}` : getItemKey?.(item, index) ?? index} role="listitem" aria-posinset={index + 1} aria-setsize={count} className="virtual-collection-item" data-collection-index={index} data-collection-key={item === undefined ? undefined : getItemKey?.(item, index)}>
            {item === undefined ? renderPlaceholder?.(index) ?? <div className="virtual-collection-loading" style={{ minHeight: estimateSize }} aria-label={`Loading item ${index + 1}`}>Loading…</div> : renderItem(item, index)}
          </div>;
        })}
      </div>)}
      </div>
    </div>}
  </div>;
}
