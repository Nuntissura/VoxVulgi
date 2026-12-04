import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { GalleryState } from "./Gallery";
import { SB_IDS, groupDigits, idFor, type GalleryItem } from "./galleryModel";
import {
  defineTag,
  isRunStarted,
  moveInAlbum,
  readSourcebookItem,
  saveTagLinks,
  toSourcebookError,
  waitForRun,
  type ItemLink,
  type RunProgress,
  type TagKind,
  type TagMoveTo,
} from "./sourcebookApi";
import { entriesOf, entryById, entryByName, tidyTagName } from "./tagCatalog";

/**
 * WP-0360 viewer rows (VV-0360-POLICY-004, 005, 011): "Tags" and "Albums" with chips, a field that lists the
 * existing names as you type (Enter or Add; a new name makes the tag or album), removal with Undo, and, while
 * an album filter is on, "Move: Start · Earlier · Later · End" in the album's own order with an exact Undo.
 */
type Links = { itemId: string; links: ItemLink[]; loaded: boolean; error: string };
type Status = { itemId: string; text: string; error: boolean; undo: (() => Promise<void>) | null };
export type MoveWhere = "start" | "earlier" | "later" | "end";

export const moveSentence = (where: MoveWhere, album: string) => ({
  start: `Moved to the start of ${album}.`,
  earlier: `Moved earlier in ${album}.`,
  later: `Moved later in ${album}.`,
  end: `Moved to the end of ${album}.`,
})[where];

export function useViewerTags(gallery: GalleryState, item: GalleryItem | undefined, index: number) {
  const itemId = item?.id ?? null;
  const catalog = gallery.catalogState;
  const [links, setLinks] = useState<Links | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [busy, setBusy] = useState(false);
  const [text, setText] = useState<Record<TagKind, string>>({ tag: "", album: "" });
  const current = useRef(itemId);
  current.current = itemId;
  const outside = useRef(gallery);
  outside.current = gallery;

  const reload = useCallback(async (id: string, mark: boolean) => {
    try {
      const answer = await readSourcebookItem(id);
      const list = answer.links ?? [];
      if (mark) outside.current.markTags(id, list.filter((link) => link.kind === "tag").map((link) => link.tag_id));
      if (current.current === id) setLinks({ itemId: id, links: list, loaded: true, error: "" });
    } catch (error) {
      if (current.current === id) setLinks({ itemId: id, links: [], loaded: false, error: toSourcebookError(error).message });
    }
  }, []);

  useEffect(() => {
    setText({ tag: "", album: "" });
    if (!itemId) return;
    void reload(itemId, false);
  }, [itemId, reload]);

  const own = links?.itemId === itemId ? links : null;
  const nameOf = (tagId: string) => entryById(catalog, tagId)?.name ?? "…";

  /** After a change: names and counts read again; a filtered view reads its chain again (the item may leave it). */
  const changed = (id: string) => {
    void reload(id, true);
    void outside.current.catalog.refresh();
    if (outside.current.request.tag_ids.length || outside.current.request.album_id) outside.current.refreshView();
  };

  const run = async (id: string, work: () => Promise<Omit<Status, "itemId" | "error"> | null>) => {
    setBusy(true);
    try {
      const done = await work();
      if (done) setStatus({ itemId: id, error: false, ...done });
    } catch (error) {
      setStatus({ itemId: id, text: toSourcebookError(error).message, error: true, undo: null });
    } finally {
      setBusy(false);
    }
  };

  /**
   * D9 (decision d9-followup): a save into an album may first start an album_respace run and answer its run id;
   * the status line shows that run's progress until the save is done (a failed run shows its own message).
   */
  const reordering = (id: string) => (progress: RunProgress | null) => setStatus({
    itemId: id, error: false, undo: null,
    text: progress && progress.total ? `Reordering the album first: ${groupDigits(progress.done)} of ${groupDigits(progress.total)}…` : "Reordering the album first…",
  });
  const save = (id: string, tagId: string, linked: boolean, place?: Parameters<typeof saveTagLinks>[3]) => saveTagLinks(tagId, [id], linked, place, reordering(id));

  const undoStep = (id: string, step: () => Promise<unknown>, after?: () => void) => async () => {
    await run(id, async () => {
      await step();
      changed(id);
      after?.();
      return { text: "Undone.", undo: null };
    });
  };

  async function add(kind: TagKind) {
    const id = itemId;
    const name = tidyTagName(text[kind]);
    if (!id || !name) return;
    await run(id, async () => {
      let tagId = entryByName(catalog, kind, name)?.tag_id;
      let shown = tagId ? nameOf(tagId) : name;
      if (!tagId) {
        const made = await defineTag({ tag_id: null, kind, name, expected_rev: 0 });
        outside.current.catalog.remember({ tag_id: made.tag_id, kind: made.kind, name: made.name, rev: made.rev });
        tagId = made.tag_id;
        shown = made.name;
      }
      setText((current) => ({ ...current, [kind]: "" }));
      if (own?.links.some((link) => link.tag_id === tagId)) return { text: `${shown} is already here.`, undo: null };
      const answer = await save(id, tagId, true);
      changed(id);
      // null: an album_respace run made the save; the links read again show it.
      if (answer && !answer.changed.length) return { text: `${shown} is already here.`, undo: null };
      const linked = tagId;
      return { text: `Added ${shown}.`, undo: undoStep(id, () => save(id, linked, false)) };
    });
  }

  async function remove(link: ItemLink) {
    const id = itemId;
    if (!id) return;
    const name = nameOf(link.tag_id);
    await run(id, async () => {
      await save(id, link.tag_id, false);
      changed(id);
      // Undo puts an album member back at its exact place (place {pos}).
      const back = () => save(id, link.tag_id, true, link.kind === "album" && link.pos ? { pos: link.pos } : undefined);
      return { text: `Removed ${name}.`, undo: undoStep(id, back) };
    });
  }

  const albumId = gallery.request.album_id;
  const albumLink = own?.links.find((link) => link.kind === "album" && link.tag_id === albumId) ?? null;
  const total = gallery.rows.total;
  const exactEnd = gallery.totalText === String(total);
  const neighbour = (delta: number) => gallery.itemAt(index + delta);

  useEffect(() => {
    if (!albumLink) return;
    if (index > 0 && !neighbour(-1)) gallery.ensureIndex(index - 1);
    if (index + 1 < total && !neighbour(1)) gallery.ensureIndex(index + 1);
  }, [albumLink?.tag_id, index, total]);

  const canMove = (where: MoveWhere) => {
    if (!albumLink || busy) return false;
    if (where === "start" || where === "earlier") return index > 0 && (where === "start" || neighbour(-1) !== undefined);
    if (where === "later") return index + 1 < total && neighbour(1) !== undefined;
    return index + 1 < total || !exactEnd;
  };

  async function move(where: MoveWhere) {
    const id = itemId;
    if (!id || !albumId || !albumLink || !canMove(where)) return;
    const album = nameOf(albumId);
    const before = neighbour(-1)?.id;
    const after = neighbour(1)?.id;
    const to: TagMoveTo = where === "start" ? "start" : where === "end" ? "end" : where === "earlier" ? { before: before! } : { after: after! };
    const target = where === "start" ? 0 : where === "end" ? Math.max(0, total - 1) : where === "earlier" ? index - 1 : index + 1;
    const from = index;
    await run(id, async () => {
      const answer = await moveInAlbum(albumId, id, to, albumLink.rev);
      let previous = albumLink.pos;
      if (isRunStarted(answer)) {
        // A move that needs a longer order key respaces the album first, then saves the move (decision order-keys).
        await waitForRun(answer.run_id, "viewer", reordering(id));
      } else {
        previous = answer.previous_pos ?? previous;
      }
      outside.current.refreshView();
      outside.current.setViewer({ index: target, slideshow: false });
      void reload(id, false);
      const put = previous;
      const undo = put ? undoStep(id, () => save(id, albumId, true, { pos: put }), () => {
        outside.current.refreshView();
        outside.current.setViewer({ index: from, slideshow: false });
      }) : null;
      return { text: moveSentence(where, album), undo };
    });
  }

  return { gallery, itemId, links: own, status: status?.itemId === itemId ? status : null, busy, text, setText, add, remove, move, canMove, albumLink, albumId, nameOf };
}

export type ViewerTagsState = ReturnType<typeof useViewerTags>;

function Row({ tags, kind }: { tags: ViewerTagsState; kind: TagKind }) {
  const listId = useId();
  const { links, busy } = tags;
  const own = (links?.links ?? []).filter((link) => link.kind === kind);
  const known = new Set(own.map((link) => link.tag_id));
  const value = tags.text[kind];
  const label = kind === "tag" ? "Tags" : "Albums";
  const choices = entriesOf(tags.gallery.catalogState, kind).filter((entry) => !known.has(entry.tag_id));
  return <div className="sb-tagrow" data-testid={`sb-viewer-${kind}-row`}>
    <span className="sb-tagrow-label">{label}</span>
    {own.map((link) => {
      const name = tags.nameOf(link.tag_id);
      return <span key={link.tag_id} className="sb-chip sb-chip-dark">{name}
        <button type="button" className="sb-chip-x" disabled={busy} aria-label={`Remove ${kind === "tag" ? "tag" : "from album"} ${name}`} data-agent-action-id={idFor(kind === "tag" ? SB_IDS.viewerTagRemove : SB_IDS.viewerAlbumRemove, link.tag_id)} data-agent-effect-class="reversible_state_change" onClick={() => void tags.remove(link)}>×</button>
      </span>;
    })}
    <input
      type="text"
      list={listId}
      value={value}
      placeholder={kind === "tag" ? "+ Add tag" : "+ Add to album"}
      aria-label={kind === "tag" ? "Add tag" : "Add to album"}
      disabled={!links?.loaded}
      data-agent-action-id={kind === "tag" ? SB_IDS.viewerTagInput : SB_IDS.viewerAlbumInput}
      data-agent-effect-class="read_only"
      data-agent-input-kind="text"
      onChange={(event) => { const next = event.currentTarget.value; tags.setText((current) => ({ ...current, [kind]: next })); }}
      onKeyDown={(event: ReactKeyboardEvent<HTMLInputElement>) => { if (event.key === "Enter") { event.preventDefault(); void tags.add(kind); } }}
    />
    <datalist id={listId}>{choices.map((entry) => <option key={entry.tag_id} value={entry.name} />)}</datalist>
    <button type="button" className="sb-btn-small" disabled={busy || !tidyTagName(value) || !links?.loaded} data-agent-action-id={kind === "tag" ? SB_IDS.viewerTagAdd : SB_IDS.viewerAlbumAdd} data-agent-effect-class="reversible_state_change" onClick={() => void tags.add(kind)}>Add</button>
  </div>;
}

/** The Tags and Albums rows under the facts, with their status line. */
export function ViewerTagRows({ tags }: { tags: ViewerTagsState }) {
  const { status, links } = tags;
  return <div className="sb-viewer-tags" data-testid="sb-viewer-tags">
    <Row tags={tags} kind="tag" />
    <Row tags={tags} kind="album" />
    {links?.error ? <p className="sb-tagstatus sb-saveerror">Could not read the tags: {links.error}</p> : null}
    {status ? <p className={`sb-tagstatus${status.error ? " sb-saveerror" : ""}`} role={status.error ? "alert" : "status"} data-testid="sb-viewer-tag-state">{status.text}
      {status.undo ? <> <button type="button" className="sb-btn-small" disabled={tags.busy} data-agent-action-id={SB_IDS.viewerTagUndo} data-agent-effect-class="reversible_state_change" onClick={() => void status.undo?.()}>Undo</button></> : null}
    </p> : null}
  </div>;
}

/** "Move: Start · Earlier · Later · End" while an album filter is on and the item is in that album. */
export function ViewerMoves({ tags, position }: { tags: ViewerTagsState; position: string }) {
  if (!tags.albumLink || !tags.albumId) return null;
  const button = (where: MoveWhere, label: string, id: string) =>
    <button type="button" disabled={!tags.canMove(where)} data-agent-action-id={id} data-agent-effect-class="reversible_state_change" onClick={() => void tags.move(where)}>{label}</button>;
  return <span className="sb-moves" data-testid="sb-viewer-moves">
    <span>Move:</span>
    {button("start", "Start", SB_IDS.viewerMoveStart)}
    <span className="sb-sep" aria-hidden="true">·</span>
    {button("earlier", "Earlier", SB_IDS.viewerMoveEarlier)}
    <span className="sb-sep" aria-hidden="true">·</span>
    {button("later", "Later", SB_IDS.viewerMoveLater)}
    <span className="sb-sep" aria-hidden="true">·</span>
    {button("end", "End", SB_IDS.viewerMoveEnd)}
    <span className="sb-muted-dark">in album “{tags.nameOf(tags.albumId)}”, {position}</span>
  </span>;
}
