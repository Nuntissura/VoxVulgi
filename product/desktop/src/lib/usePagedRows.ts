import { useCallback, useEffect, useMemo, useRef, useState } from "react";

export type RowsPage<T> = { items: T[]; total: number };
export type PagedRowsOptions<T> = {
  queryKey: string;
  enabled?: boolean;
  pageSize?: number;
  retainPreviousOnQueryChange?: boolean;
  loadPage: (offset: number, limit: number) => Promise<RowsPage<T>>;
};

type QueryState<T> = {
  key: string;
  pageSize: number;
  generation: number;
  total: number;
  pages: Map<number, T[]>;
  stale: Set<number>;
  range: [number, number];
  failed: Set<number>;
  error: string | null;
};

function retainedForQuery<T>(current: QueryState<T>, retained: QueryState<T> | null, key: string, retain: boolean): QueryState<T> | null {
  if (!retain || (current.key === key && (current.pages.size > 0 || current.error !== null))) return null;
  if (current.key !== key && current.total > 0 && current.pages.size > 0) return current;
  return retained;
}

function itemAt<T>(current: QueryState<T>, index: number): T | undefined {
  return current.pages.get(Math.floor(index / current.pageSize))?.[index % current.pageSize];
}

export function usePagedRows<T>({ queryKey, enabled = true, pageSize = 200, retainPreviousOnQueryChange = false, loadPage }: PagedRowsOptions<T>) {
  const size = Math.max(1, Math.trunc(pageSize));
  const key = `${size}:${queryKey}`;
  const [revision, redraw] = useState(0);
  const mounted = useRef(false);
  const state = useRef<QueryState<T>>({ key, pageSize: size, generation: 0, total: 0, pages: new Map(), stale: new Set(), range: [0, 0], failed: new Set(), error: null });
  const retained = useRef<QueryState<T> | null>(null);
  const flight = useRef<{ generation: number; page: number } | null>(null);
  const config = useRef({ key, enabled, size, retainPreviousOnQueryChange, loadPage });
  config.current = { key, enabled, size, retainPreviousOnQueryChange, loadPage };
  const pumpRef = useRef<() => void>(() => {});
  const notify = useCallback(() => { if (mounted.current) redraw((value) => value + 1); }, []);

  const pump = useCallback(() => {
    const current = state.current;
    const options = config.current;
    if (!mounted.current || !options.enabled || current.key !== options.key || flight.current) return;
    const firstPage = Math.floor(current.range[0] / options.size);
    const lastPage = Math.floor(current.range[1] / options.size);
    let page = firstPage;
    while (page <= lastPage && ((current.pages.has(page) && !current.stale.has(page)) || current.failed.has(page))) page += 1;
    if (page > lastPage) return;
    const generation = current.generation;
    flight.current = { generation, page };
    notify();
    Promise.resolve().then(() => options.loadPage(page * options.size, options.size)).then((result) => {
      if (state.current !== current || config.current.key !== current.key) return;
      if (!Number.isSafeInteger(result.total) || result.total < 0 || result.items.length > options.size) throw new Error("Invalid collection page");
      if (!result.items.length && page * options.size < result.total) throw new Error("Collection changed while loading; refresh to retry");
      current.total = result.total;
      current.pages.set(page, result.items);
      retained.current = null;
      current.stale.delete(page);
      const lastIndex = Math.max(0, result.total - 1);
      current.range = [Math.min(current.range[0], lastIndex), Math.min(current.range[1], lastIndex)];
      for (const cachedPage of [...current.pages.keys()].sort((a, b) => Math.abs(b - firstPage) - Math.abs(a - firstPage))) {
        if (current.pages.size <= 8) break;
        if (cachedPage < firstPage || cachedPage > lastPage) { current.pages.delete(cachedPage); current.stale.delete(cachedPage); }
      }
    }).catch((error: unknown) => {
      if (state.current !== current || config.current.key !== current.key) return;
      current.failed.add(page);
      current.error = String(error);
    }).finally(() => {
      flight.current = null;
      notify();
      pumpRef.current();
    });
  }, [notify]);
  pumpRef.current = pump;

  const refresh = useCallback((options?: { preserveRange?: boolean }) => {
    const previous = state.current;
    const next = config.current;
    const preserve = options?.preserveRange && previous.key === next.key;
    if (preserve && flight.current?.generation === previous.generation) return;
    if (previous.key !== next.key || !next.retainPreviousOnQueryChange) {
      retained.current = retainedForQuery(previous, retained.current, next.key, next.retainPreviousOnQueryChange);
    }
    state.current = { key: next.key, pageSize: next.size, generation: previous.generation + 1, total: preserve ? previous.total : 0, pages: preserve ? new Map(previous.pages) : new Map(), stale: preserve ? new Set(previous.pages.keys()) : new Set(), range: preserve ? previous.range : [0, 0], failed: new Set(), error: null };
    notify();
    pumpRef.current();
  }, [notify]);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    if (!retainPreviousOnQueryChange) retained.current = null;
    if (state.current.key !== key) refresh();
    else pumpRef.current();
  }, [key, enabled, refresh, retainPreviousOnQueryChange]);

  const ensureRange = useCallback((start: number, end: number) => {
    const current = state.current;
    const options = config.current;
    if (current.key !== options.key || retainedForQuery(current, retained.current, options.key, options.retainPreviousOnQueryChange)) return;
    const last = Math.max(0, current.total - 1);
    const first = Math.max(0, Math.min(last, Math.floor(start)));
    current.range = [first, Math.max(first, Math.min(last, first + options.size * 4 - 1, Math.floor(end)))];
    pumpRef.current();
  }, []);
  const retry = useCallback(() => {
    state.current.failed.clear();
    state.current.error = null;
    notify();
    pumpRef.current();
  }, [notify]);
  const getItem = useCallback((index: number): T | undefined => {
    const options = config.current;
    if (state.current.key !== options.key) return undefined;
    return itemAt(state.current, index);
  }, []);
  const getDisplayItem = useCallback((index: number): T | undefined => {
    const current = state.current;
    const options = config.current;
    const previous = retainedForQuery(current, retained.current, options.key, options.retainPreviousOnQueryChange);
    if (previous) return itemAt(previous, index);
    if (current.key === options.key) return itemAt(current, index);
  }, []);
  const current = state.current;
  const matches = current.key === key;
  const previous = retainedForQuery(current, retained.current, key, retainPreviousOnQueryChange);
  const loadedItems = useMemo(() => state.current.key === key
    ? [...state.current.pages.entries()].sort(([a], [b]) => a - b).flatMap(([, items]) => items)
    : [], [revision, key]);
  return {
    total: matches ? current.total : 0,
    getItem,
    loadedItems,
    displayTotal: previous?.total ?? (matches ? current.total : 0),
    displayKey: previous?.key ?? key,
    getDisplayItem,
    showingPrevious: previous !== null,
    ensureRange,
    loading: enabled && (!matches || flight.current !== null || (current.pages.size === 0 && current.failed.size === 0)),
    error: matches ? current.error : null,
    retry,
    refresh,
  };
}
