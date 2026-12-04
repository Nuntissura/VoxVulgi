import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { MAX_TAG_FILTERS, MAX_VIEW_ITEMS, defineTag, toSourcebookError, type TagDefineAnswer, type TagEntry, type TagKind } from "./sourcebookApi";
import { entriesOf, entryById, foldTagName, itemsText, tidyTagName, type TagCatalogState } from "./tagCatalog";

/**
 * WP-0360 Tag ▾ and Album ▾ (VV-0360-POLICY-007, 012, 027; governance/mockups/WP-0360/tags_and_albums.html):
 * popovers under their toolbar button with a filter field, the filter line under the toolbar, and the
 * Manage drawer at the right edge with a table. No cards; every control declares its agent action.
 */
const WORDS = {
  tag: {
    button: "Tag", filter: "Filter tags", placeholder: "Filter tags…", none: "No tags yet. Open a picture and use + Add tag to make one.",
    hint: `Up to ${MAX_TAG_FILTERS} tags; an item must carry all of them. Counts are tagged items.`, view: "Tag this view…", manage: "Manage tags…", title: "Manage tags",
  },
  album: {
    button: "Album", filter: "Filter albums", placeholder: "Filter albums…", none: "No albums yet. New album… makes one.",
    hint: "One album at a time; it shows in the album's own order.", view: "Add this view to album…", manage: "Manage albums…", title: "Manage albums",
  },
} as const;

export type Box = { left: number; top: number; right: number; bottom: number };
export type PopoverPlace = { left: number; width: number; up: boolean; maxHeight: number };
/** Space kept between a popover and the frame's edge, and between the popover and its button. */
export const POP_MARGIN = 8;
export const POP_GAP = 4;
export const POP_WIDTH = 300;

/**
 * WP-0360 D2: where a menu popover goes so all of it stays inside the frame that clips it (the Sourcebook page,
 * which ends at the visible app frame, intersected with the window). `left` is relative to the button. It opens
 * below, or above when there is more room there and it does not fit below; `maxHeight` caps it to the room it has,
 * and the popover scrolls inside (its footer, with Manage…, stays reachable).
 */
export function placePopover(anchor: Box, natural: { width: number; height: number }, frame: Box): PopoverPlace {
  const width = Math.max(0, Math.min(natural.width || POP_WIDTH, frame.right - frame.left - 2 * POP_MARGIN));
  const leftEdge = Math.max(frame.left + POP_MARGIN, Math.min(anchor.left, frame.right - POP_MARGIN - width));
  const below = Math.max(0, frame.bottom - POP_MARGIN - (anchor.bottom + POP_GAP));
  const above = Math.max(0, anchor.top - POP_GAP - (frame.top + POP_MARGIN));
  const up = natural.height > below && above > below;
  return { left: Math.round(leftEdge - anchor.left), width: Math.round(width), up, maxHeight: Math.floor(up ? above : below) };
}

/** The box a popover must stay in: the closest element that clips it, within the window. */
export function frameBox(element: HTMLElement): Box {
  const view = element.ownerDocument.defaultView;
  const viewport = { left: 0, top: 0, right: view?.innerWidth ?? 0, bottom: view?.innerHeight ?? 0 };
  let clip: HTMLElement | null = element.parentElement;
  while (clip && view) {
    const style = view.getComputedStyle(clip);
    if (/(hidden|auto|scroll|clip)/.test(`${style.overflow}${style.overflowX}${style.overflowY}`)) break;
    clip = clip.parentElement;
  }
  if (!clip) return viewport;
  const rect = clip.getBoundingClientRect();
  return { left: Math.max(viewport.left, rect.left), top: Math.max(viewport.top, rect.top), right: Math.min(viewport.right || rect.right, rect.right), bottom: Math.min(viewport.bottom || rect.bottom, rect.bottom) };
}

/** Places an open popover with placePopover, again when the window is resized. */
function usePopoverPlace(open: boolean, anchor: { current: HTMLElement | null }) {
  const ref = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<PopoverPlace | null>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    const button = anchor.current;
    if (!open || !element || !button) { setPlace(null); return; }
    const view = element.ownerDocument.defaultView;
    const measure = () => {
      const rect = button.getBoundingClientRect();
      const next = placePopover({ left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom }, { width: POP_WIDTH, height: element.scrollHeight }, frameBox(button));
      setPlace((current) => (current && current.left === next.left && current.width === next.width && current.up === next.up && current.maxHeight === next.maxHeight ? current : next));
    };
    measure();
    view?.addEventListener("resize", measure);
    return () => view?.removeEventListener("resize", measure);
  }, [open]);
  const style = place
    ? { left: place.left, width: place.width, maxHeight: place.maxHeight, ...(place.up ? { top: "auto", bottom: `calc(100% + ${POP_GAP}px)` } : {}) }
    : undefined;
  return { ref, style, up: place?.up ?? false };
}

export function TagMenu({ kind, catalog, active, onChoose, onOpen, onViewRun, onManage, onNewAlbum, busy }: {
  kind: TagKind;
  catalog: TagCatalogState;
  /** The filters of this kind that are on. */
  active: readonly string[];
  onChoose: (tagId: string) => void;
  onOpen: () => void;
  onViewRun: () => void;
  onManage: () => void;
  /** Makes an album (or answers the album holding that name); resolves to an error sentence or null. */
  onNewAlbum?: (name: string) => Promise<string | null>;
  busy: boolean;
}) {
  const words = WORDS[kind];
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [note, setNote] = useState("");
  const anchor = useRef<HTMLSpanElement>(null);
  const place = usePopoverPlace(open, anchor);

  useEffect(() => {
    if (!open) return;
    const doc = anchor.current?.ownerDocument;
    if (!doc) return;
    const outside = (event: Event) => { if (!anchor.current?.contains(event.target as Node)) setOpen(false); };
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape") setOpen(false); };
    doc.addEventListener("mousedown", outside);
    doc.addEventListener("keydown", escape);
    return () => { doc.removeEventListener("mousedown", outside); doc.removeEventListener("keydown", escape); };
  }, [open]);

  const toggle = () => {
    if (!open) { onOpen(); setText(""); setNote(""); setNaming(false); setName(""); }
    setOpen(!open);
  };
  const needle = foldTagName(tidyTagName(text));
  const entries = entriesOf(catalog, kind).filter((entry) => !needle || foldTagName(entry.name).includes(needle));
  const full = kind === "tag" && active.length >= MAX_TAG_FILTERS;

  async function makeAlbum() {
    if (!onNewAlbum) return;
    if (!naming) { setNaming(true); setNote(""); return; }
    const clean = tidyTagName(name);
    if (!clean) { setNote("Type a name for the album."); return; }
    const failure = await onNewAlbum(clean);
    if (failure) { setNote(failure); return; }
    setNote(`The album ${clean} is ready.`);
    setNaming(false);
    setName("");
  }

  return <span className="sb-anchor" ref={anchor}>
    <button
      type="button"
      className={active.length ? "sb-menu-on" : undefined}
      aria-haspopup="true"
      aria-expanded={open}
      data-agent-action-id={kind === "tag" ? SB_IDS.tagMenu : SB_IDS.albumMenu}
      data-agent-effect-class="read_only"
      onClick={toggle}
    >{words.button} ▾</button>
    {open ? <div className={`sb-pop${place.up ? " sb-pop-up" : ""}`} ref={place.ref} style={place.style} role="group" aria-label={kind === "tag" ? "Tags" : "Albums"} data-testid={`sb-${kind}-menu`}>
      <input
        type="search"
        value={text}
        placeholder={words.placeholder}
        aria-label={words.filter}
        data-agent-action-id={kind === "tag" ? SB_IDS.tagFilterSearch : SB_IDS.albumFilterSearch}
        data-agent-effect-class="read_only"
        data-agent-input-kind="text"
        onChange={(event) => setText(event.currentTarget.value)}
      />
      {catalog.error && !catalog.loaded ? <p className="sb-pophint" role="alert">Could not read the {kind === "tag" ? "tags" : "albums"}: {catalog.error}</p> : null}
      {entries.length ? <ul className="sb-optlist">
        {entries.map((entry) => {
          const on = active.includes(entry.tag_id);
          return <li key={entry.tag_id}>
            <button
              type="button"
              className="sb-opt"
              aria-pressed={on}
              disabled={!on && full}
              data-agent-action-id={idFor(kind === "tag" ? SB_IDS.filterTag : SB_IDS.filterAlbum, entry.tag_id)}
              data-agent-effect-class="read_only"
              onClick={() => { onChoose(entry.tag_id); if (kind === "album") setOpen(false); }}
            ><span className="sb-optname">{on ? "✓ " : ""}{entry.name}</span><span className="sb-optcount">{groupDigits(entry.count ?? 0)}</span></button>
          </li>;
        })}
      </ul> : <p className="sb-pophint">{catalog.loaded && !text ? words.none : catalog.loaded ? "Nothing matches." : "Loading…"}</p>}
      <p className="sb-pophint">{words.hint}</p>
      <div className="sb-popfoot">
        {kind === "album" ? <>
          {naming ? <input
            type="text"
            value={name}
            placeholder="Album name"
            aria-label="New album name"
            data-agent-action-id={SB_IDS.albumNewName}
            data-agent-effect-class="read_only"
            data-agent-input-kind="text"
            onChange={(event) => setName(event.currentTarget.value)}
            onKeyDown={(event: ReactKeyboardEvent<HTMLInputElement>) => { if (event.key === "Enter") { event.preventDefault(); void makeAlbum(); } }}
          /> : null}
          <button type="button" data-agent-action-id={SB_IDS.albumNew} data-agent-effect-class="reversible_state_change" onClick={() => void makeAlbum()}>{naming ? "Make album" : "New album…"}</button>
        </> : null}
        <button type="button" disabled={busy} data-agent-action-id={kind === "tag" ? SB_IDS.tagView : SB_IDS.albumView} data-agent-effect-class="reversible_state_change" onClick={() => { setOpen(false); onViewRun(); }}>{words.view}</button>
        <button type="button" data-agent-action-id={kind === "tag" ? SB_IDS.tagsManage : SB_IDS.albumsManage} data-agent-effect-class="read_only" onClick={() => { setOpen(false); onManage(); }}>{words.manage}</button>
      </div>
      {note ? <p className="sb-pophint" role="status">{note}</p> : null}
    </div> : null}
  </span>;
}

/** "Showing: Tag: red gown × · Tag: stage × · Album: best ×  Clear filters"; nothing while no filter is on. */
export function FilterLine({ catalog, tagIds, albumId, onRemove, onClear }: {
  catalog: TagCatalogState;
  tagIds: readonly string[];
  albumId: string | null;
  onRemove: (tagId: string) => void;
  onClear: () => void;
}) {
  const filters = [...tagIds.map((id) => ({ id, word: "Tag" })), ...(albumId ? [{ id: albumId, word: "Album" }] : [])];
  if (!filters.length) return null;
  return <div className="sb-fline" data-testid="sb-gallery-filter-line">
    <span className="sb-fline-head">Showing:</span>
    {filters.map((filter, index) => {
      const name = entryById(catalog, filter.id)?.name ?? (catalog.loaded ? "(no longer listed)" : "…");
      return <span key={filter.id} className="sb-fline-item">
        {index > 0 ? <span className="sb-sep" aria-hidden="true">·</span> : null}
        <span className="sb-chip" data-testid={`sb-filter-chip-${filter.word.toLowerCase()}`}>{filter.word}: {name}
          <button type="button" className="sb-chip-x" aria-label={`Remove the filter ${filter.word}: ${name}`} data-agent-action-id={idFor(SB_IDS.filterRemove, filter.id)} data-agent-effect-class="read_only" onClick={() => onRemove(filter.id)}>×</button>
        </span>
      </span>;
    })}
    <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.filtersClear} data-agent-effect-class="read_only" onClick={onClear}>Clear filters</button>
  </div>;
}

type RowMode = { tagId: string; mode: "rename" | "merge" | "delete"; draft: string; target: string; error: string };

/** The Manage drawer: Name, Items, Rename, Merge into…, Delete; rename inline, delete and merge ask inline. */
export function TagDrawer({ kind, catalog, busy, onClose, onRenamed, onRetire }: {
  kind: TagKind;
  catalog: TagCatalogState;
  busy: boolean;
  onClose: () => void;
  onRenamed: (entry: TagEntry, answer: TagDefineAnswer) => void;
  onRetire: (entry: TagEntry, into: TagEntry | null) => void;
}) {
  const [row, setRow] = useState<RowMode | null>(null);
  const [saving, setSaving] = useState(false);
  const entries = entriesOf(catalog, kind);
  const words = WORDS[kind];
  const open = (entry: TagEntry, mode: RowMode["mode"]) => setRow({ tagId: entry.tag_id, mode, draft: entry.name, target: "", error: "" });
  const edit = (patch: Partial<RowMode>) => setRow((current) => (current ? { ...current, ...patch } : current));

  async function saveName(entry: TagEntry) {
    if (!row) return;
    const name = tidyTagName(row.draft);
    if (!name) { edit({ error: kind === "tag" ? "A tag needs a name." : "An album needs a name." }); return; }
    if (name === entry.name) { setRow(null); return; }
    setSaving(true);
    try {
      const answer = await defineTag({ tag_id: entry.tag_id, kind: entry.kind, name, expected_rev: entry.rev });
      setRow(null);
      onRenamed(entry, answer);
    } catch (error) {
      edit({ error: toSourcebookError(error).message });
    } finally {
      setSaving(false);
    }
  }

  const cell = (entry: TagEntry) => {
    const current = row?.tagId === entry.tag_id ? row : null;
    const count = entry.count ?? 0;
    const over = count > MAX_VIEW_ITEMS;
    const renaming = current?.mode === "rename";
    const rows = [<tr key={entry.tag_id} className={current ? "sb-row-on" : undefined} data-testid={`sb-tags-row-${entry.tag_id}`}>
      <td>{renaming
        ? <input type="text" value={current.draft} aria-label={`New name for ${entry.name}`} data-agent-action-id={idFor(SB_IDS.tagsRenameInput, entry.tag_id)} data-agent-effect-class="read_only" data-agent-input-kind="text"
          onChange={(event) => edit({ draft: event.currentTarget.value, error: "" })}
          onKeyDown={(event: ReactKeyboardEvent<HTMLInputElement>) => { if (event.key === "Enter") { event.preventDefault(); void saveName(entry); } }} />
        : entry.name}</td>
      <td className="sb-num">{groupDigits(count)}</td>
      <td className="sb-rowacts">
        <button type="button" className={renaming ? "btn-primary" : undefined} disabled={busy || saving} data-agent-action-id={idFor(SB_IDS.tagsRename, entry.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => (renaming ? void saveName(entry) : open(entry, "rename"))}>{renaming ? "Save name" : "Rename"}</button>
        {renaming
          ? <button type="button" data-agent-action-id={idFor(SB_IDS.tagsRenameCancel, entry.tag_id)} data-agent-effect-class="read_only" onClick={() => setRow(null)}>Cancel</button>
          : <>
            <button type="button" disabled={busy || entries.length < 2} data-agent-action-id={idFor(SB_IDS.tagsMerge, entry.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => open(entry, "merge")}>Merge into…</button>
            <button type="button" disabled={busy} data-agent-action-id={idFor(SB_IDS.tagsDelete, entry.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => open(entry, "delete")}>Delete</button>
          </>}
      </td>
    </tr>];
    if (current?.mode === "merge") {
      const targets = entries.filter((other) => other.tag_id !== entry.tag_id);
      const target = entryById(catalog, current.target);
      rows.push(<tr key={`${entry.tag_id}-merge`} className="sb-row-on sb-rowx"><td colSpan={3}>
        {over ? <span className="sb-say sb-say-warn">{entry.name} is on {itemsText(count)}; a merge takes at most {groupDigits(MAX_VIEW_ITEMS)}.</span> : <>
          <span>Merge {entry.name} into</span>
          <select aria-label={`Merge ${entry.name} into`} value={current.target} data-agent-action-id={idFor(SB_IDS.tagsMergeTarget, entry.tag_id)} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => edit({ target: event.currentTarget.value })}>
            <option value="">{kind === "tag" ? "Choose a tag" : "Choose an album"}</option>
            {targets.map((other) => <option key={other.tag_id} value={other.tag_id}>{other.name}</option>)}
          </select>
          <button type="button" className="btn-primary" disabled={!target || busy} data-agent-action-id={idFor(SB_IDS.tagsMergeConfirm, entry.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => { if (target) { setRow(null); onRetire(entry, target); } }}>Merge</button>
        </>}
        <button type="button" data-agent-action-id={idFor(SB_IDS.tagsMergeCancel, entry.tag_id)} data-agent-effect-class="read_only" onClick={() => setRow(null)}>Cancel</button>
      </td></tr>);
    }
    if (current?.mode === "delete") {
      const question = kind === "tag"
        ? `Remove the tag ${entry.name} from ${itemsText(count)}?`
        : `Delete the album ${entry.name}? Its ${itemsText(count)} stay in the library; only the album and its order go.`;
      rows.push(<tr key={`${entry.tag_id}-delete`} className="sb-row-on sb-rowx"><td colSpan={3}>
        {over ? <span className="sb-say sb-say-warn">{entry.name} is on {itemsText(count)}; a delete takes at most {groupDigits(MAX_VIEW_ITEMS)}.</span> : <>
          <span className="sb-say sb-say-warn" data-testid="sb-tags-delete-question">{question}</span>
          <button type="button" className="btn-primary" disabled={busy} data-agent-action-id={idFor(SB_IDS.tagsDeleteConfirm, entry.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => { setRow(null); onRetire(entry, null); }}>{kind === "tag" ? "Remove" : "Delete"}</button>
        </>}
        <button type="button" data-agent-action-id={idFor(SB_IDS.tagsDeleteCancel, entry.tag_id)} data-agent-effect-class="read_only" onClick={() => setRow(null)}>Cancel</button>
      </td></tr>);
    }
    if (current?.error) rows.push(<tr key={`${entry.tag_id}-error`} className="sb-rowx"><td colSpan={3}><span className="sb-say sb-say-stop" role="alert">{current.error}</span></td></tr>);
    return rows;
  };

  return <aside className="sb-drawer" aria-label={words.title} data-testid={`sb-${kind}-drawer`}>
    <div className="sb-drawer-head">
      <h2>{words.title}</h2>
      <button type="button" data-agent-action-id={SB_IDS.tagsDrawerClose} data-agent-effect-class="read_only" onClick={onClose}>Close</button>
    </div>
    {entries.length ? <table className="sb-tagtable">
      <thead><tr><th scope="col">Name</th><th scope="col" className="sb-num">Items</th><th scope="col"><span className="sb-vh">Changes</span></th></tr></thead>
      <tbody>{entries.flatMap(cell)}</tbody>
    </table> : <p className="sb-muted">{catalog.loaded ? words.none : "Loading…"}</p>}
    <p className="sb-muted">{kind === "tag"
      ? "Rename applies to every item at once. Merge moves the items to a tag of the same kind. Delete removes the tag from its items; no picture or video is deleted. Undo is on the status line."
      : "Rename applies at once. Merge appends the album's items after the other album's, in their order. Delete removes the album and its order; no picture or video is deleted. Undo is on the status line."}</p>
  </aside>;
}
