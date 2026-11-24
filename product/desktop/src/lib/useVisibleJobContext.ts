import { useCallback, useEffect, useRef, useState } from "react";

type Request = { id: string; revision: string };
type ContextState<Item, Output> = {
  key: string;
  desired: Map<string, string>;
  completed: Map<string, string>;
  failed: Map<string, string>;
  items: Record<string, Item>;
  outputs: Record<string, Output>;
};

export function useVisibleJobContext<Item extends { id: string }, Output extends { item_id: string }>({ queryKey, enabled, requests, batchSize, loadItems, loadOutputs }: {
  queryKey: string; enabled: boolean; requests: Request[]; batchSize: number;
  loadItems: (itemIds: string[]) => Promise<Item[]>;
  loadOutputs: (itemIds: string[]) => Promise<Output[]>;
}) {
  const [snapshot, setSnapshot] = useState<{ key: string; items: Record<string, Item>; outputs: Record<string, Output> }>({ key: queryKey, items: {}, outputs: {} });
  const state = useRef<ContextState<Item, Output>>({ key: queryKey, desired: new Map(), completed: new Map(), failed: new Map(), items: {}, outputs: {} });
  const mounted = useRef(false);
  const flight = useRef(false);
  const config = useRef({ queryKey, enabled, requests, batchSize, loadItems, loadOutputs });
  config.current = { queryKey, enabled, requests, batchSize, loadItems, loadOutputs };
  const pumpRef = useRef<() => void>(() => {});
  const publish = useCallback(() => {
    if (mounted.current) setSnapshot({ key: state.current.key, items: { ...state.current.items }, outputs: { ...state.current.outputs } });
  }, []);
  const pump = useCallback(() => {
    const current = state.current;
    const options = config.current;
    if (!mounted.current || !options.enabled || current.key !== options.queryKey || flight.current) return;
    const batch = [...current.desired].filter(([id, revision]) => current.completed.get(id) !== revision && current.failed.get(id) !== revision)
      .sort(([a], [b]) => Number(current.completed.has(a)) - Number(current.completed.has(b)))
      .slice(0, Math.max(1, options.batchSize));
    if (!batch.length) return;
    flight.current = true;
    const itemIds = batch.map(([id]) => id);
    Promise.allSettled([Promise.resolve().then(() => options.loadItems(itemIds)), Promise.resolve().then(() => options.loadOutputs(itemIds))]).then(([items, outputs]) => {
      if (state.current !== current || config.current.queryKey !== current.key || !config.current.enabled) return;
      const byItem = new Map(items.status === "fulfilled" ? items.value.map(item => [item.id, item]) : []);
      const byOutput = new Map(outputs.status === "fulfilled" ? outputs.value.map(output => [output.item_id, output]) : []);
      for (const [id, revision] of batch) {
        if (!current.desired.has(id)) continue;
        if (items.status === "fulfilled" && outputs.status === "fulfilled") current.completed.set(id, revision);
        else current.failed.set(id, revision);
        if (current.desired.get(id) !== revision) continue;
        if (items.status === "fulfilled") {
          const item = byItem.get(id);
          if (item) current.items[id] = item; else delete current.items[id];
        }
        if (outputs.status === "fulfilled") {
          const output = byOutput.get(id);
          if (output) current.outputs[id] = output; else delete current.outputs[id];
        }
      }
      publish();
    }).finally(() => { flight.current = false; pumpRef.current(); });
  }, [publish]);
  pumpRef.current = pump;
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const requestKey = JSON.stringify(requests);
  useEffect(() => {
    if (state.current.key !== queryKey) state.current = { key: queryKey, desired: new Map(), completed: new Map(), failed: new Map(), items: {}, outputs: {} };
    const current = state.current;
    current.desired = new Map(enabled ? config.current.requests.map(({ id, revision }) => [id, revision]) : []);
    for (const id of new Set([...Object.keys(current.items), ...Object.keys(current.outputs), ...current.completed.keys(), ...current.failed.keys()])) {
      if (!current.desired.has(id)) { delete current.items[id]; delete current.outputs[id]; current.completed.delete(id); current.failed.delete(id); }
    }
    publish();
    pumpRef.current();
  }, [queryKey, enabled, requestKey, publish]);
  const refresh = useCallback(() => {
    state.current.completed.clear();
    state.current.failed.clear();
    pumpRef.current();
  }, []);
  return snapshot.key === queryKey ? { ...snapshot, refresh } : { key: queryKey, items: {}, outputs: {}, refresh };
}
