import { invoke } from "@tauri-apps/api/core";
import type { LibraryItem } from "../components/archiver/libraryTypes";

export type LibraryGroupingItem = Pick<LibraryItem, "id" | "media_path" | "source_uri" | "title" | "source_type" | "canonical_service">;
export type LibraryCollectionSnapshot = { item_ids: string[]; filtered_total: number; grouping_items: LibraryGroupingItem[] };
export type LibraryCollectionReader = {
  snapshot: () => Promise<LibraryCollectionSnapshot>;
  hydrate: (ids: string[]) => Promise<LibraryItem[]>;
};

let libraryCollectionSequence = 0;

export function libraryCollectionReader(predicates: Record<string, unknown>, includeGrouping = false, explainSearch = false): LibraryCollectionReader {
  const options = Object.fromEntries(Object.entries(predicates).map(([key, value]) => [key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`), value]));
  const requestId = `library-collection-${++libraryCollectionSequence}-${Date.now()}`;
  let spans = 0;
  const identity = (kind: string) => ({ requestId, spanId: `${requestId}-${kind}-${++spans}` });
  return {
    snapshot: () => invoke<LibraryCollectionSnapshot>("library_collection_snapshot", { options, includeGrouping, ...identity("snapshot") }),
    hydrate: (itemIds) => invoke<LibraryItem[]>("library_query_rows", { itemIds, ...(explainSearch ? { searchQuery: options.query ?? null } : {}), ...identity("rows") }),
  };
}

export function createLibraryCollection(reader: LibraryCollectionReader, arrange?: (snapshot: LibraryCollectionSnapshot) => string[], include?: (id: string) => boolean) {
  let snapshot: Promise<{ ids: string[]; total: number }> | undefined;
  let pending = false;
  const read = () => snapshot ??= (() => { pending = true; return reader.snapshot(); })().then((result) => {
    if (result.item_ids.length !== result.filtered_total) throw new Error("Incomplete library result. Reload the collection.");
    const item_ids = include ? result.item_ids.filter(include) : result.item_ids;
    const ids = arrange ? arrange({ ...result, item_ids, filtered_total: item_ids.length }) : item_ids;
    if (ids.length !== item_ids.length) throw new Error("Incomplete library grouping. Reload the collection.");
    return { ids, total: ids.length };
  }).catch((error: unknown) => { snapshot = undefined; throw error; }).finally(() => { pending = false; });
  return {
    async loadPage(offset: number, limit: number) {
      const result = await read();
      const ids = result.ids.slice(offset, offset + Math.min(1000, limit));
      const items = ids.length ? await reader.hydrate(ids) : [];
      if (items.length !== ids.length || items.some((item, index) => item.id !== ids[index])) throw new Error("Library changed while loading. Reload the collection.");
      return { items, total: result.total };
    },
    async selectAll() { return (await read()).ids; },
    invalidate() { if (!pending) snapshot = undefined; },
  };
}
