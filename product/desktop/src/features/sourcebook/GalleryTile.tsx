import { useEffect, useRef, useState } from "react";
import type { TileLoader, TileOutcome } from "../../shared/tiles/tileLoader";
import type { GalleryTilesRegistry } from "../../shared/tiles/tilesSettled";
import { captionLines, durationText, hasTile, kindWord, mediaKind, tileActionId, type GalleryItem } from "./galleryModel";

type TileView = { state: "pending" } | TileOutcome;

export function GalleryTile({ item, index, captions, favourite, hasNote = false, loader, registry, onOpen }: {
  item: GalleryItem;
  index: number;
  captions: boolean;
  favourite: boolean;
  hasNote?: boolean;
  loader: TileLoader;
  registry: GalleryTilesRegistry;
  onOpen: (index: number) => void;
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

  const caption = captionLines(item);
  const word = kindWord(kind);
  const length = kind === "video" ? durationText(item.duration_ms) : "";
  const noPreview = view.state === "no_preview" || view.state === "failed";
  // data-has-note tells agents about the note also while captions are off (WP-0359 A28).
  return <figure className="sb-tile" data-has-note={hasNote ? "true" : undefined}>
    <button
      ref={buttonRef}
      type="button"
      className="sb-tile-open"
      data-agent-action-id={tileActionId(item.id)}
      data-agent-effect-class="read_only"
      aria-label={`Open ${word.toLowerCase()} ${index + 1}: ${caption.title}`}
      onClick={() => onOpen(index)}
    >
      <span className={`sb-tile-frame${kind === "video" && !noPreview ? " sb-video" : ""}`}>
        {view.state === "loaded"
          ? <img className="sb-tile-img" src={view.url} alt="" draggable={false} onLoad={() => handleRef.current?.setState("loaded")} onError={() => { setView({ state: "failed" }); handleRef.current?.setState("failed"); }} />
          : noPreview ? <span className="sb-no-preview"><span>No preview</span><span>{word}</span></span> : null}
        {favourite ? <span className="sb-fav" aria-label="Favourite">★</span> : null}
        {length ? <span className="sb-len">{length}</span> : null}
      </span>
    </button>
    {captions ? <figcaption className="sb-caption"><span>{caption.title}</span><span className="sb-caption-line">{caption.line}{hasNote ? <span className="sb-tile-note" role="img" aria-label="Has a note">✎</span> : null}</span></figcaption> : null}
  </figure>;
}
