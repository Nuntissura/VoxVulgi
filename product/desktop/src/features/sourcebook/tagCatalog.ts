import { groupDigits } from "./galleryModel";
import { listTags, toSourcebookError, type TagEntry, type TagKind } from "./sourcebookApi";

/**
 * WP-0360 interface.frontend.files tagCatalog.ts: the sourcebook.tags.list cache the menus, chips and viewer
 * read, refreshed after every tag save and every run. Names come from here; tiles and links carry ids only.
 */
export type TagCatalogState = { tags: readonly TagEntry[]; loaded: boolean; error: string | null; version: number };

/** The comparison key of VV-0360-TD-005: composed form, lowercase, composed again (no compatibility folding). */
export function foldTagName(name: string): string {
  return name.normalize("NFC").toLowerCase().normalize("NFC");
}

/** The display form the backend stores: composed, trimmed, white space runs as one space. */
export function tidyTagName(text: string): string {
  return text.normalize("NFC").replace(/\s+/gu, " ").trim();
}

const byName = (a: TagEntry, b: TagEntry) => {
  const left = foldTagName(a.name);
  const right = foldTagName(b.name);
  return left < right ? -1 : left > right ? 1 : a.tag_id < b.tag_id ? -1 : 1;
};

export function createTagCatalog(load: () => Promise<{ tags: TagEntry[] }> = () => listTags(null, false, true)) {
  let state: TagCatalogState = { tags: [], loaded: false, error: null, version: 0 };
  const listeners = new Set<() => void>();
  let flight: Promise<void> | null = null;
  let again = false;
  const publish = (next: Partial<TagCatalogState>) => {
    state = { ...state, ...next, version: state.version + 1 };
    for (const listener of [...listeners]) listener();
  };

  async function pull(): Promise<void> {
    do {
      again = false;
      try {
        const answer = await load();
        publish({ tags: (answer.tags ?? []).filter((entry) => entry.state === "active"), loaded: true, error: null });
      } catch (error) {
        publish({ error: toSourcebookError(error).message });
      }
    } while (again);
  }

  return {
    snapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** One read at a time; a refresh asked during a read reads once more after it. */
    refresh(): Promise<void> {
      if (flight) { again = true; return flight; }
      flight = pull().finally(() => { flight = null; });
      return flight;
    },
    /** Puts a tag the backend just answered (define) into the list before the next read. */
    remember(entry: Pick<TagEntry, "tag_id" | "kind" | "name" | "rev"> & Partial<TagEntry>) {
      const current = state.tags.find((tag) => tag.tag_id === entry.tag_id);
      const merged: TagEntry = { state: "active", merged_into: null, count: current?.count ?? 0, ...current, ...entry };
      publish({ tags: [...state.tags.filter((tag) => tag.tag_id !== entry.tag_id), merged] });
    },
  };
}

export type TagCatalog = ReturnType<typeof createTagCatalog>;

/** Active tags or albums of a catalog snapshot, by name (byte order of the fold, never locale order). */
export function entriesOf(state: TagCatalogState, kind: TagKind): TagEntry[] {
  return state.tags.filter((entry) => entry.kind === kind).sort(byName);
}

export const entryById = (state: TagCatalogState, tagId: string): TagEntry | undefined => state.tags.find((entry) => entry.tag_id === tagId);

/** The active tag or album of that kind holding the name's fold, if one is listed. */
export function entryByName(state: TagCatalogState, kind: TagKind, name: string): TagEntry | undefined {
  const fold = foldTagName(tidyTagName(name));
  return state.tags.find((entry) => entry.kind === kind && foldTagName(entry.name) === fold);
}

/** Up to `shown` names for the tile caption and "+N" for the rest (VV-0360-POLICY-006). */
export function tileTagText(state: TagCatalogState, ids: readonly string[] | null | undefined, more = 0, shown = 2): { names: string[]; chips: string[]; extra: number; label: string } {
  const names = (ids ?? []).map((id) => entryById(state, id)?.name).filter((name): name is string => Boolean(name));
  const unnamed = (ids ?? []).length - names.length;
  const chips = names.slice(0, shown);
  const extra = names.length - chips.length + unnamed + Math.max(0, more);
  const rest = unnamed + Math.max(0, more);
  const label = names.length ? `Tags: ${names.join(", ")}${rest ? ` and ${groupDigits(rest)} more` : ""}` : rest ? `${groupDigits(rest)} tags` : "";
  return { names, chips, extra, label };
}

/** "1 item", "1,284 items". */
export const itemsText = (count: number) => `${groupDigits(count)} ${count === 1 ? "item" : "items"}`;
