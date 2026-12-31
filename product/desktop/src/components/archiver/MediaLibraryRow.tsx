import type { LibraryItem } from "./libraryTypes";
import { MediaDestination } from "./MediaDestination";
import "./ArchiverWorkspace.css";
import "./MediaCollections.css";

type MediaLibraryRowProps = {
  more?: React.ReactNode;
  item: LibraryItem;
  selected: boolean;
  favorite: boolean;
  busy: boolean;
  opening: boolean;
  duration: string;
  provider: string;
  hostDownloads?: string;
  inspecting?: boolean;
  search?: string;
  onSelect: () => void;
  onFavorite: () => void;
  onOpen: () => void;
  onInspect: () => void;
};

const matchLabels = {
  title: "title", remote_title: "provider title", title_override: "custom title",
  file_path: "file path", source_url: "source reference", codec: "codec",
  provider_id: "provider ID", uploader: "uploader or channel", source_title: "subscription title", tag: "tag",
} satisfies Record<NonNullable<LibraryItem["search_match_reason"]>, string>;

export function mediaLibraryMatchLabel(item: LibraryItem, search?: string) {
  return search && item.search_match_reason && !item.title.toLowerCase().includes(search.toLowerCase())
    ? matchLabels[item.search_match_reason] : null;
}

export function MediaLibraryRow({ item, selected, favorite, busy, opening, duration, provider, hostDownloads, inspecting, search, onSelect, onFavorite, onOpen, onInspect, more }: MediaLibraryRowProps) {
  const deleted = item.file_status !== "available";
  const observation = item.availability_observation;
  const status = item.file_status === "available"
    ? observation ? { present: "In library", missing: "Last seen missing", unreachable: "Storage unreachable", slow: "Check timed out" }[observation.state] : "In library"
    : item.file_status === "delete_pending" ? "Deletion needs review" : "Deleted";
  const reason = mediaLibraryMatchLabel(item, search);
  return <div role="row" className={`media-library-compact-row${selected ? " is-selected" : ""}`} aria-selected={selected} data-testid={`library-item-${item.id}`}>
    <div role="cell"><input type="checkbox" checked={selected} disabled={busy} aria-label={`Select ${item.title || item.media_path}`} data-agent-action-id={`library.item.select.${item.id}`} data-agent-effect-class="read_only" onChange={onSelect} /></div>
    <div role="cell"><button type="button" className="media-favorite" aria-label={favorite ? "Remove from favorites" : "Add to favorites"} aria-pressed={favorite} disabled={busy} data-agent-action-id={`library.item.favorite.${item.id}`} data-agent-effect-class="reversible_state_change" onClick={onFavorite}>{favorite ? "★" : "☆"}</button></div>
    <div role="cell" className="media-library-title">
      <button type="button" className="media-library-inspect-title" disabled={busy} aria-expanded={inspecting ?? false} data-agent-action-id={`library.item.inspect.${item.id}`} data-agent-effect-class="read_only" onClick={onInspect}>{item.title || item.media_path}</button>
      <MediaDestination path={item.media_path} hostDownloads={hostDownloads} compact />
      {reason && <small className="media-library-match-reason">Matched {reason}</small>}
    </div>
    <div role="cell" className="media-library-duration">{duration}</div>
    <div role="cell">{provider}</div>
    <div role="cell">{new Date(item.created_at_ms).toLocaleDateString()}</div>
    <div role="cell" title={observation && !deleted ? `Last checked ${new Date(observation.observedAtMs).toLocaleString()}` : undefined}>{status}</div>
    <div role="cell" className="library-row-actions">{!deleted && <button type="button" disabled={busy || opening} data-agent-action-id={`library.item.open.${item.id}`} data-agent-effect-class="external_probe" onClick={onOpen}>{opening ? "Opening…" : "Open"}</button>}{more}</div>
  </div>;
}
