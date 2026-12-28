import { useCallback, useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { MediaLibraryPlayback } from "../../components/archiver/MediaLibraryPlayback";
import { openPathBestEffort } from "../../lib/pathOpener";
import { toggleFavourite } from "../../shared/favourites";
import type { TileOutcome } from "../../shared/tiles/tileLoader";
import type { GalleryState } from "./Gallery";
import { NoteEditor } from "./NoteEditor";
import { SourcebookHelp } from "./SourcebookHelp";
import { ViewerBroughtIn } from "./ViewerBroughtIn";
import { ViewerEvents } from "./ViewerEvents";
import { ViewerMoves, ViewerTagRows, useViewerTags } from "./ViewerTags";
import { ViewerBookButton, ViewerBookStatus, ViewerWhoRows, useViewerWho } from "./ViewerWho";
import { SB_IDS, SLIDESHOW_INTERVAL_MS, hasTile, itemTitle, kindWord, mediaKind, nextSlideshowIndex, viewerFacts } from "./galleryModel";
import { setHiddenEverywhere, toSourcebookError } from "./sourcebookApi";
import { isFullRow } from "./galleryCollection";
import { FaceReview, faceReadAction } from "./FaceReview";

type SaveState = { itemId: string; state: "saving" | "saved" | "error"; message?: string } | null;
type HideState = { itemId: string; state: "saving" | "hidden" | "shown" | "error"; message?: string } | null;
type Playback = "loading" | "ready" | "failed";
const PLAYER_CLASS = "media-library-inline-playback";
const fromPlayer = (event: Event) => event.target instanceof Element && event.target.classList.contains(PLAYER_CLASS);

/** WP-0365: `scope` names the shelf the viewer walks ("No event yet · Kept · Sat 4 Apr 2026") on the Brought in tab. */
export function Viewer({ gallery, scope }: { gallery: GalleryState; scope?: string }) {
  const state = gallery.viewer!;
  const { rows, setViewer, ensureIndex, kindAt, loader } = gallery;
  const total = rows.total;
  const item = gallery.itemAt(state.index);
  // The viewer always shows a full row: a lean page row is fetched ahead of the tiles (lead decision d1-cold-first-screen).
  const full = isFullRow(item);
  const kind = item ? mediaKind(item) : null;
  const stageRef = useRef<HTMLDivElement>(null);
  const [faceStage, setFaceStage] = useState<HTMLDivElement | null>(null);
  const [faceReviewItem, setFaceReviewItem] = useState<string>();
  const [playback, setPlayback] = useState<Playback>("loading");
  const [tile, setTile] = useState<TileOutcome | null>(null);
  const [save, setSave] = useState<SaveState>(null);
  const [hide, setHide] = useState<HideState>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const [openError, setOpenError] = useState("");
  const [waiting, setWaiting] = useState(false);
  const tags = useViewerTags(gallery, item, state.index);
  const who = useViewerWho(gallery, item);
  const clearBookStatus = who.clearStatus;

  // Moving to another item drops the last save line; only a shrinking result set keeps it (see saveLine).
  const show = useCallback((index: number, slideshow = false) => { setSave(null); setHide(null); setFaceReviewItem(undefined); clearBookStatus(); setViewer({ index, slideshow }); }, [setViewer, clearBookStatus]);
  const move = useCallback((delta: number) => {
    if (total <= 0) return;
    show(Math.min(total - 1, Math.max(0, state.index + delta)));
  }, [show, state.index, total]);
  const close = gallery.closeViewer;
  const empty = total === 0 && (!rows.loading || rows.error !== null);

  useEffect(() => {
    if (item && !full) gallery.ensureFull(item.id);
  }, [item?.id, full, gallery.ensureFull]);

  useEffect(() => {
    if (total > 0 && state.index >= total) setViewer({ index: total - 1, slideshow: state.slideshow });
    else if (!item && total > 0) ensureIndex(state.index);
  }, [item, state.index, state.slideshow, total, ensureIndex, setViewer]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
      if (event.key === "ArrowLeft") { event.preventDefault(); move(-1); }
      else if (event.key === "ArrowRight") { event.preventDefault(); move(1); }
      else if (event.key === "Escape") { event.preventDefault(); close(); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [move, close]);

  useEffect(() => {
    setPlayback("loading");
    setOpenError("");
    const stage = stageRef.current;
    if (!stage) return;
    const ready = (event: Event) => { if (fromPlayer(event)) setPlayback("ready"); };
    const failed = (event: Event) => { if (fromPlayer(event)) setPlayback("failed"); };
    stage.addEventListener("canplay", ready, true);
    stage.addEventListener("load", ready, true);
    stage.addEventListener("error", failed, true);
    return () => {
      stage.removeEventListener("canplay", ready, true);
      stage.removeEventListener("load", ready, true);
      stage.removeEventListener("error", failed, true);
    };
  }, [item?.id]);

  useEffect(() => {
    setTile(null);
    if (!item || !kind || !hasTile(kind)) return;
    const handle = loader.request({ itemId: item.id, mediaPath: item.media_path ?? "", priority: "view", display: true }, setTile);
    return () => handle.release();
  }, [item?.id, item?.media_path, kind, loader]);

  useEffect(() => {
    if (!state.slideshow) return;
    const current = gallery.itemAt(state.index);
    const delay = waiting ? 250 : current && mediaKind(current) !== "image" ? 0 : SLIDESHOW_INTERVAL_MS;
    const timer = window.setTimeout(() => {
      const step = nextSlideshowIndex(state.index, total, kindAt);
      if (!step) { setWaiting(false); show(state.index, false); return; }
      if (step.kind === "wait") { ensureIndex(step.index); setWaiting(true); return; }
      setWaiting(false);
      show(step.index, true);
    }, delay);
    return () => window.clearTimeout(timer);
  }, [state.slideshow, state.index, total, kindAt, ensureIndex, show, waiting, rows.loadedItems]);

  async function toggle() {
    if (!item) return;
    const itemId = item.id;
    setSave({ itemId, state: "saving" });
    // A move to another item while saving drops the line, so the receipt only lands on its own save.
    const settle = (next: NonNullable<SaveState>) => setSave((current) => (current?.itemId === itemId ? next : current));
    try {
      gallery.setFavourites(await toggleFavourite(itemId));
      settle({ itemId, state: "saved" });
    } catch (error) {
      settle({ itemId, state: "error", message: error instanceof Error ? error.message : String(error) });
    }
  }

  // Hide everywhere asks no confirmation; the status keeps its Undo after the item left this view (WP-0359 A29).
  async function changeHidden(itemId: string, hidden: boolean) {
    setHide({ itemId, state: "saving" });
    const settle = (next: NonNullable<HideState>) => setHide((current) => (current?.itemId === itemId ? next : current));
    try {
      await setHiddenEverywhere([itemId], hidden);
      gallery.markHidden(itemId, hidden);
      settle({ itemId, state: hidden ? "hidden" : "shown" });
    } catch (error) {
      settle({ itemId, state: "error", message: toSourcebookError(error).message });
    }
  }

  const favourite = item ? gallery.favourites.has(item.id) : false;
  const hidden = item ? gallery.isHidden(item) : false;
  // The save line stays after the saved item left the result set (un-favouriting in the Favourites kind).
  const savedElsewhere = save !== null && save.itemId !== item?.id;
  const word = kind ? kindWord(kind) : "";
  const facts = item && full ? viewerFacts(item, who.dateFact) : [];
  const position = total > 0 ? { text: `${state.index + 1} / ${gallery.totalText}`, label: `Item ${state.index + 1} of ${gallery.totalText}` }
    : empty ? { text: "0 / 0", label: "No items in this view" } : { text: "… / …", label: "Loading items" };
  const faceAllowed = !!item && kind === "image" && !state.slideshow;
  const faceOpen = faceAllowed && faceReviewItem === item?.id;
  return <div className={faceAllowed ? "sb-viewer sb-viewer-with-faces" : "sb-viewer"} role="dialog" aria-modal="true" aria-label="Viewer" data-testid="sb-viewer" data-no-drag="true" data-slideshow={state.slideshow ? "on" : "off"}>
    <div className="sb-viewer-top">
      <span className="sb-viewer-title">{item ? itemTitle(item) : empty ? "Nothing to show" : "Loading…"}</span>
      <span className="sb-spacer" />
      <span className="sb-viewer-pos" data-testid="sb-viewer-position" aria-label={position.label}>{position.text}</span>
      {tags.albumId ? <span className="sb-viewer-album" data-testid="sb-viewer-album">Album: {tags.nameOf(tags.albumId)}</span> : null}
      {gallery.subjectId ? <span className="sb-viewer-album" data-testid="sb-viewer-subject">Subject: {gallery.subjectLabel(gallery.subjectId)}</span> : null}
      {scope ? <span className="sb-viewer-album" data-testid="sb-viewer-scope">{scope}</span> : null}
      <span className="sb-spacer" />
      <button type="button" aria-pressed={state.slideshow} disabled={empty} data-agent-action-id={SB_IDS.viewerSlideshow} data-agent-effect-class="read_only" onClick={() => show(state.index, !state.slideshow)}>{state.slideshow ? "❚❚ Pause" : "▶ Slideshow"}</button>
      {faceAllowed && <button type="button" aria-expanded={faceOpen} {...faceReadAction("viewer")}
        onClick={() => setFaceReviewItem(faceOpen ? undefined : item?.id)}>{faceOpen ? "Close face review" : "Review faces"}</button>}
      <button type="button" className="sb-help-btn" aria-label="Help for the viewer" aria-expanded={helpOpen} data-agent-action-id={SB_IDS.viewerHelp} data-agent-effect-class="read_only" onClick={() => setHelpOpen((open) => !open)}>?</button>
      <button type="button" aria-label="Close viewer" data-agent-action-id={SB_IDS.viewerClose} data-agent-effect-class="read_only" onClick={close}>✕ Close</button>
    </div>
    {helpOpen ? <SourcebookHelp dark closeActionId={SB_IDS.viewerHelpClose} onClose={() => setHelpOpen(false)} /> : null}
    {/* /agent/ui_audit reports data-testid elements with their class_name, so the playback state is readable there as sb-playback-<state>. */}
    <div className={`sb-viewer-stage sb-playback-${playback}`} ref={stageRef} data-testid="sb-viewer-stage" data-playback-state={playback}>
      <button type="button" className="sb-navbtn" aria-label="Previous" disabled={state.index <= 0 || total === 0} data-agent-action-id={SB_IDS.viewerPrevious} data-agent-effect-class="read_only" onClick={() => move(-1)}>‹</button>
      <div className="sb-viewer-media" key={item?.id ?? `pending-${state.index}`} ref={setFaceStage}>
        {tile?.state === "loaded" ? <img className="sb-viewer-tile" src={tile.url} alt="" draggable={false} /> : null}
        {!item ? <p role="status" className="sb-viewer-wait">{empty ? "Nothing left to show in this view." : "Loading…"}</p>
          : kind === "other" ? <span className="sb-no-preview"><span>No preview</span><span>{word}</span></span>
          : <MediaLibraryPlayback itemId={item.id} path={item.media_path} mediaKind={kind ?? "video"} />}
      </div>
      <button type="button" className="sb-navbtn" aria-label="Next" disabled={state.index >= total - 1} data-agent-action-id={SB_IDS.viewerNext} data-agent-effect-class="read_only" onClick={() => move(1)}>›</button>
    </div>
    {faceOpen && item ? <FaceReview key={item.id} itemId={item.id} stage={faceStage} className="sb-viewer-face-panel" /> : <div className="sb-viewer-meta">
      <div className="sb-viewer-about">
      {item && !full ? <p className="sb-viewer-wait" role="status" data-testid="sb-viewer-details-wait">{gallery.status.fullError ? `Could not load the details: ${gallery.status.fullError}` : "Loading details…"}</p> : null}
      {item ? <ViewerWhoRows who={who} /> : null}
      {item ? <ViewerEvents itemId={item.id} /> : null}
      {item ? <ViewerBroughtIn itemId={item.id} /> : null}
      <dl className="sb-facts" data-testid="sb-viewer-facts" data-full-row={full ? "true" : "false"}>
        {facts.map((fact) => <div key={fact.label} className="sb-fact">
          <dt>{fact.label}</dt>
          <dd>{fact.value}{fact.link ? <> · <a href={fact.link} onClick={(event) => { event.preventDefault(); void openUrl(fact.link!).catch((error: unknown) => setOpenError(String(error))); }}>open the page it came from</a></> : null}</dd>
        </div>)}
      </dl>
      {item ? <ViewerTagRows tags={tags} /> : null}
      {item ? <NoteEditor key={item.id} itemId={item.id} title={itemTitle(item)} onSaved={gallery.markNote} onLostSave={gallery.setSaveNotice} /> : null}
      </div>
      <div className="sb-viewer-actions">
        <button type="button" aria-pressed={favourite} disabled={!item || save?.state === "saving"} data-agent-action-id={SB_IDS.viewerFavourite} data-agent-effect-class="reversible_state_change" onClick={() => void toggle()}>{favourite ? "★ Favourite" : "☆ Favourite"}</button>
        {save?.state === "saving" ? <span className="sb-savestate" role="status">Saving…</span> : null}
        {save?.state === "saved" ? <span className="sb-savestate" role="status">{savedElsewhere ? "Saved. It is no longer in this view." : "Saved"}</span> : null}
        {save?.state === "error" ? <span className="sb-saveerror" role="alert">{save.message}</span> : null}
        {item ? <ViewerBookButton who={who} /> : null}
        {item ? hidden
          ? <button type="button" disabled={hide?.state === "saving"} data-agent-action-id={SB_IDS.viewerUnhide} data-agent-effect-class="reversible_state_change" onClick={() => void changeHidden(item.id, false)}>Show again</button>
          : <button type="button" disabled={hide?.state === "saving"} data-agent-action-id={SB_IDS.viewerHide} data-agent-effect-class="reversible_state_change" onClick={() => void changeHidden(item.id, true)}>Hide everywhere</button>
          : null}
        {hide?.state === "saving" ? <span className="sb-savestate" role="status" data-testid="sb-viewer-hide-state">Saving…</span> : null}
        {hide?.state === "hidden" ? <span className="sb-savestate" role="status" data-testid="sb-viewer-hide-state">Hidden everywhere. <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.viewerHideUndo} data-agent-effect-class="reversible_state_change" onClick={() => void changeHidden(hide.itemId, false)}>Undo</button></span> : null}
        {hide?.state === "shown" ? <span className="sb-savestate" role="status" data-testid="sb-viewer-hide-state">Shown again</span> : null}
        {hide?.state === "error" ? <span className="sb-saveerror" role="alert">{hide.message}</span> : null}
        <ViewerBookStatus who={who} />
        {item ? <ViewerMoves tags={tags} position={position.text.replace(" / ", " of ")} /> : null}
        {gallery.saveNotice ? <span className="sb-saveerror" role="alert">{gallery.saveNotice}</span> : null}
        {item && kind === "video" ? <button type="button" onClick={() => void openPathBestEffort(item.media_path).catch((error: unknown) => setOpenError(String(error)))}>Open in your player</button> : null}
        {openError ? <span className="sb-saveerror" role="alert">{openError}</span> : null}
      </div>
    </div>}
  </div>;
}
