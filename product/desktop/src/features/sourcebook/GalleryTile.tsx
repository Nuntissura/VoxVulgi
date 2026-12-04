import { useEffect, useRef, useState } from "react";
import type { TileLoader, TileOutcome } from "../../shared/tiles/tileLoader";
import type { GalleryTilesRegistry } from "../../shared/tiles/tilesSettled";
import { SB_IDS, captionLines, durationText, groupDigits, hasTile, idFor, kindWord, mediaKind, tileActionId, type GalleryItem } from "./galleryModel";

type TileView = { state: "pending" } | TileOutcome;
/** WP-0360 tile chips (VV-0360-POLICY-006): up to two names, "+N" for the rest, and the names for the accessible name. */
export type TileTags = { chips: string[]; extra: number; label: string };
const NO_TAGS: TileTags = { chips: [], extra: 0, label: "" };

/** WP-0361: why a tile of a book's Hidden view is hidden (VV-0361-POLICY-018, 045 d). */
export function hiddenMark(item: GalleryItem, inBook: boolean, hiddenEverywhere: boolean): string {
  if (!inBook) return "";
  if (item.sb_book?.hidden_in_book) return "Hidden from this book";
  return hiddenEverywhere ? "Hidden everywhere" : "";
}

export function GalleryTile({ item, index, captions, favourite, hasNote = false, loader, registry, onOpen, tags = NO_TAGS, noteMatch = false, selecting = false, picked = false, onPick, who = NO_TAGS, inBook = false, hiddenEverywhere = false }: {
  item: GalleryItem;
  index: number;
  captions: boolean;
  favourite: boolean;
  hasNote?: boolean;
  loader: TileLoader;
  registry: GalleryTilesRegistry;
  onOpen: (index: number) => void;
  tags?: TileTags;
  /** Found by Find only through its note (sb_match "note"). */
  noteMatch?: boolean;
  /** Select mode: a click or Space picks the tile instead of opening it. */
  selecting?: boolean;
  picked?: boolean;
  onPick?: (itemId: string) => void;
  /** WP-0361 subject chips (VV-0361-POLICY-027), shown before the tags. */
  who?: TileTags;
  /** A Subject filter is on: the caption dates the item by its book date with up or dl. */
  inBook?: boolean;
  hiddenEverywhere?: boolean;
}) {
  const kind = mediaKind(item);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const handleRef = useRef<ReturnType<GalleryTilesRegistry["register"]> | null>(null);
  const [view, setView] = useState<TileView>({ state: "pending" });

  useEffect(() => {
    const entry = registry.register(buttonRef.current);
    handleRef.current = entry;
    if (!hasTile(kind)) {
      setView({ state: "no_preview" });
      entry.setState("no_preview");
      return () => { handleRef.current = null; entry.unregister(); };
    }
    setView({ state: "pending" });
    const tile = loader.request({ itemId: item.id, mediaPath: item.media_path ?? "", priority: "view", display: true }, (outcome) => {
      setView(outcome);
      if (outcome.state !== "loaded") entry.setState(outcome.state);
    });
    return () => {
      handleRef.current = null;
      tile.release();
      entry.unregister();
    };
  }, [item.id, item.media_path, kind, loader, registry]);

  const caption = captionLines(item, inBook);
  const word = kindWord(kind);
  const length = kind === "video" ? durationText(item.duration_ms) : "";
  const noPreview = view.state === "no_preview" || view.state === "failed";
  const hidden = hiddenMark(item, inBook, hiddenEverywhere);
  // The accessible name lists the tile's subjects and tags also while captions are off (VV-0360-POLICY-006).
  const name = `${selecting ? "Pick" : "Open"} ${word.toLowerCase()} ${index + 1}: ${caption.title}${who.label ? `. ${who.label}` : ""}${tags.label ? `. ${tags.label}` : ""}${hidden ? `. ${hidden}` : ""}`;
  // data-has-note tells agents about the note also while captions are off (WP-0359 A28).
  return <figure className={`sb-tile${selecting && picked ? " sb-tile-picked" : ""}`} data-has-note={hasNote ? "true" : undefined} data-picked={selecting ? (picked ? "true" : "false") : undefined}>
    <button
      ref={buttonRef}
      type="button"
      className="sb-tile-open"
      data-agent-action-id={selecting ? idFor(SB_IDS.tilePick, item.id) : tileActionId(item.id)}
      data-agent-effect-class="read_only"
      aria-label={name}
      aria-pressed={selecting ? picked : undefined}
      onClick={() => (selecting ? onPick?.(item.id) : onOpen(index))}
      onKeyDown={(event) => { if (selecting && event.key === " ") { event.preventDefault(); onPick?.(item.id); } }}
    >
      <span className={`sb-tile-frame${kind === "video" && !noPreview ? " sb-video" : ""}`}>
        {view.state === "loaded"
          ? <img className="sb-tile-img" src={view.url} alt="" draggable={false} onLoad={() => handleRef.current?.setState("loaded")} onError={() => { setView({ state: "failed" }); handleRef.current?.setState("failed"); }} />
          : noPreview ? <span className="sb-no-preview"><span>No preview</span><span>{word}</span></span> : null}
        {favourite ? <span className="sb-fav" aria-label="Favourite">★</span> : null}
        {length ? <span className="sb-len">{length}</span> : null}
        {selecting && picked ? <span className="sb-pick" aria-hidden="true">✓</span> : null}
        {hidden ? <span className={`sb-hidmark${item.sb_book?.hidden_in_book ? " sb-hidmark-book" : ""}`} data-testid="sb-tile-hidden-mark" aria-hidden="true">{hidden}</span> : null}
      </span>
    </button>
    {captions ? <figcaption className="sb-caption">
      <span>{caption.title}</span>
      <span className="sb-caption-line">{caption.line}{hasNote ? <span className="sb-tile-note" role="img" aria-label="Has a note">✎</span> : null}{noteMatch ? <span className="sb-tile-note-match" data-testid="sb-tile-note-match">in note</span> : null}</span>
      {who.chips.length || who.extra || tags.chips.length || tags.extra ? <span className="sb-caption-tags" data-testid="sb-tile-tags">
        {who.chips.map((chip, at) => <span key={`who-${at}-${chip}`} className="sb-chip sb-chip-tile sb-chip-who" data-testid="sb-tile-who">{chip}</span>)}
        {who.extra ? <span className="sb-chip-more" data-testid="sb-tile-who-more">+{groupDigits(who.extra)}</span> : null}
        {tags.chips.map((chip, at) => <span key={`${at}-${chip}`} className="sb-chip sb-chip-tile">{chip}</span>)}
        {tags.extra ? <span className="sb-chip-more">+{groupDigits(tags.extra)}</span> : null}
      </span> : null}
    </figcaption> : null}
  </figure>;
}
