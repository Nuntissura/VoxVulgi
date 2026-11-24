import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { usePagedRows, type RowsPage } from "../lib/usePagedRows";
import { VirtualCollection } from "./VirtualCollection";

export function LocalizationWorkspaceList<T extends { id: string }>({
  visible, revision, renderItem, onVisibleItems, label, estimateSize,
}: {
  visible: boolean;
  revision: number;
  renderItem: (item: T) => ReactNode;
  onVisibleItems: (items: T[]) => Promise<void>;
  label: string;
  estimateSize: number;
}) {
  const loadPage = useCallback((offset: number, limit: number) =>
    invoke<RowsPage<T>>("localization_workspace_query", { offset, limit }), []);
  const rows = usePagedRows({ queryKey: "localization-workspace", enabled: visible, pageSize: 100, loadPage });
  const [range, setRange] = useState<[number, number]>([0, 0]);
  const [checkedRevision, setCheckedRevision] = useState(0);
  const [outputError, setOutputError] = useState<string | null>(null);
  const previousRevision = useRef(revision);
  const checked = useRef(new Set<string>());
  const checking = useRef(false);
  const generation = useRef(0);
  const onRangeChange = useCallback((start: number, end: number) => {
    rows.ensureRange(start, end);
    setRange((current) => current[0] === start && current[1] === end ? current : [start, end]);
  }, [rows.ensureRange]);
  useEffect(() => {
    if (previousRevision.current === revision) return;
    previousRevision.current = revision;
    generation.current += 1;
    checked.current.clear();
    setOutputError(null);
    rows.refresh({ preserveRange: true });
  }, [revision, rows.refresh]);
  useEffect(() => {
    if (!visible || checking.current) return;
    const items: T[] = [];
    for (let index = range[0]; index <= range[1] && items.length < 40; index += 1) {
      const item = rows.getItem(index);
      if (item && !checked.current.has(item.id)) items.push(item);
    }
    if (!items.length) return;
    const currentGeneration = generation.current;
    checking.current = true;
    void onVisibleItems(items).catch((failure: unknown) => {
      if (generation.current === currentGeneration) setOutputError(String(failure));
    }).finally(() => {
      if (generation.current === currentGeneration) for (const item of items) checked.current.add(item.id);
      checking.current = false;
      setCheckedRevision((value) => value + 1);
    });
  }, [visible, range, rows.loadedItems, rows.getItem, onVisibleItems, checkedRevision]);
  return <>
    {outputError && <p role="alert">Output availability could not refresh: {outputError} <button type="button" onClick={() => { checked.current.clear(); setOutputError(null); setCheckedRevision((value) => value + 1); }}>Retry output checks</button></p>}
    {rows.error && <p role="alert">Workspace items could not load: {rows.error} <button type="button" onClick={rows.retry}>Retry</button></p>}
    <p role="status">{rows.loading && !rows.total ? "Reading workspace items…" : `${rows.total} workspace items`}</p>
    <VirtualCollection totalCount={rows.total} getItem={rows.getItem} getItemKey={(item) => item.id}
      renderItem={renderItem} onRangeChange={onRangeChange} estimateSize={estimateSize}
      enabled={visible} loading={rows.loading} resetKey="localization-workspace" label={label}
      empty="No workspace items yet. Import a local file to start." />
  </>;
}
