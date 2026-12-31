import { useId, useState, type ReactNode } from "react";
import { titleProvenanceLabel } from "../../lib/providerMetadata";
import { MediaDestination } from "./MediaDestination";
import { MediaLibraryPlayback } from "./MediaLibraryPlayback";
import { ThumbnailPreview } from "./ThumbnailPreview";
import type { LibraryItem } from "./libraryTypes";
import "./MediaLibraryInspector.css";

type CachedAvailability = {
  state: "present" | "missing" | "unreachable" | "slow";
  observedAtMs: number;
};

export type MediaLibraryInspectorProps = {
  item: LibraryItem;
  provider?: string;
  mediaKind?: string;
  duration?: string;
  titleProvenance?: string | null;
  hostDownloads?: string;
  availability?: CachedAvailability;
  activity?: ReactNode;
  busy?: boolean;
  opening?: boolean;
  onClose: () => void;
  onOpen?: () => void;
  onReveal?: () => void;
  onViewSource?: () => void;
  onLocalize?: () => void;
};

const cachedAvailabilityLabels = {
  present: "File was available",
  missing: "File was missing",
  unreachable: "Storage was unreachable",
  slow: "Storage check timed out",
} satisfies Record<CachedAvailability["state"], string>;

function formatDate(timestamp: number) {
  const date = new Date(timestamp);
  return Number.isFinite(date.getTime()) ? date.toLocaleString() : null;
}

function describeAvailability(item: LibraryItem, observation: CachedAvailability | undefined) {
  if (item.file_status === "operator_deleted") return "Deleted by operator";
  if (item.file_status === "delete_pending") return "Deletion needs review";
  if (!observation) return "In library · file availability not checked here";
  const time = formatDate(observation.observedAtMs);
  return `${cachedAvailabilityLabels[observation.state]} · ${time ? `last checked ${time}` : "cached check"}`;
}

function SourceHistory({ children, activity }: { children: ReactNode; activity?: ReactNode }) {
  const [open, setOpen] = useState(false);
  return <details className="media-library-inspector-disclosure" onToggle={(event) => setOpen(event.currentTarget.open)}>
    <summary>Source and history</summary>
    {children}
    {open && activity}
  </details>;
}

export function MediaLibraryInspector({
  item, provider, mediaKind, duration, titleProvenance, hostDownloads, availability, activity,
  busy = false, opening = false, onClose, onOpen, onReveal, onViewSource, onLocalize,
}: MediaLibraryInspectorProps) {
  const headingId = useId();
  const [showPlayback, setShowPlayback] = useState(false);
  const title = item.title || item.media_path || item.id;
  const source = provider || item.canonical_service || item.lineage_service || item.source_type || "Unknown source";
  const formats = [
    mediaKind,
    item.container,
    item.width && item.height ? `${item.width} × ${item.height}` : null,
    item.video_codec,
    item.audio_codec,
  ].filter(Boolean);
  const provenance = titleProvenance ?? titleProvenanceLabel(item.title_provenance);
  const added = formatDate(item.created_at_ms);
  const statusChanged = item.file_status_changed_at_ms === null ? null : formatDate(item.file_status_changed_at_ms);
  const blockedFileAction = busy || opening || item.file_status !== "available";
  const canPreview = item.file_status === "operator_deleted" || (!!item.thumbnail_path
    && (!availability || availability.state === "present"));
  const playable = mediaKind === "video" || mediaKind === "audio" || mediaKind === "image" ? mediaKind : null;

  return <aside
    className="media-library-inspector"
    aria-labelledby={headingId}
    data-testid="media-library-inspector"
    onKeyDown={(event) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.stopPropagation();
      onClose();
    }}
  >
    <header className="media-library-inspector-header">
      <h3 id={headingId}>Item details</h3>
      <button type="button" aria-label="Close item details" data-agent-action-id="library.inspector.close" data-agent-effect-class="read_only" onClick={onClose}>Close</button>
    </header>
    <div className="media-library-inspector-body">
      <h4>{title}</h4>
      <p className="media-library-inspector-source">{source}{duration ? ` · ${duration}` : ""}</p>
      <p className="media-library-inspector-availability" data-testid="media-library-inspector-availability">{describeAvailability(item, availability)}</p>
      <div className="media-library-inspector-actions" role="group" aria-label="Item actions">
        {onOpen && <button type="button" disabled={blockedFileAction} data-agent-action-id={`library.inspector.open.${item.id}`} data-agent-effect-class="external_probe" onClick={onOpen}>{opening ? "Opening…" : "Open file"}</button>}
        {playable && <button type="button" disabled={blockedFileAction} aria-expanded={showPlayback}
          data-agent-action-id={`library.inspector.preview.${item.id}`} data-agent-effect-class="read_only"
          onClick={() => setShowPlayback((value) => !value)}>{showPlayback ? "Close preview" : "Preview file"}</button>}
        {onReveal && <button type="button" disabled={blockedFileAction} data-agent-action-id={`library.inspector.reveal.${item.id}`} data-agent-effect-class="external_probe" onClick={onReveal}>Reveal file</button>}
        {onViewSource && <button type="button" disabled={busy} data-agent-action-id={`library.inspector.source.${item.id}`} data-agent-effect-class="external_probe" onClick={onViewSource}>View source</button>}
        {onLocalize && <button type="button" disabled={blockedFileAction} data-agent-action-id={`library.inspector.localize.${item.id}`} data-agent-effect-class="read_only" onClick={onLocalize}>Open in Localization Studio</button>}
      </div>
      {showPlayback && playable && !blockedFileAction ? <MediaLibraryPlayback key={item.id} itemId={item.id} path={item.media_path} mediaKind={playable} /> : canPreview ? <div className="media-library-inspector-preview">
        <ThumbnailPreview itemId={item.id} path={item.thumbnail_path} width={320} height={180} fit="contain" />
      </div> : <p className="media-library-inspector-preview-note">Preview unavailable for this item.</p>}
      <details key={item.id} className="media-library-inspector-disclosure">
        <summary>File and format</summary>
        <dl>
          <dt>File</dt><dd>{item.media_path ? <MediaDestination path={item.media_path} hostDownloads={hostDownloads} /> : "Path unknown"}</dd>
          <dt>Format</dt><dd>{formats.length ? formats.join(" · ") : "Unknown"}</dd>
          {added && <><dt>Added</dt><dd>{added}</dd></>}
        </dl>
      </details>
      <SourceHistory key={`${item.id}:activity`} activity={activity}>
        <dl>
          <dt>Source</dt><dd>{item.source_uri || source}</dd>
          {item.lineage_origin_kind && <><dt>Origin</dt><dd>{item.lineage_origin_kind.replace(/_/g, " ")}</dd></>}
          {provenance && <><dt>Title from</dt><dd>{provenance}{item.title_problem ? ` · ${item.title_problem.replace(/_/g, " ")}` : ""}</dd></>}
          {statusChanged && <><dt>File status changed</dt><dd>{statusChanged}</dd></>}
        </dl>
      </SourceHistory>
    </div>
  </aside>;
}
