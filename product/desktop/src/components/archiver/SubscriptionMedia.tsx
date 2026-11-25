import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm } from "@tauri-apps/plugin-dialog";
import { usePollingLoop } from "../../lib/activity";
import { VirtualCollection } from "../VirtualCollection";
import { usePagedRows } from "../../lib/usePagedRows";
import { createLibraryCollection, libraryCollectionReader } from "../../lib/libraryCollection";
import type { LibraryItem } from "./libraryTypes";
import { MediaDestination } from "./MediaDestination";
import { tauriSubscriptionMediaReader, type SubscriptionMediaView, type PendingSubscriptionJob } from "./subscriptionMediaController";
import "./ArchiverWorkspace.css";
import "./MediaCollections.css";

type RemovalEvent = {
  id: number;
  item_id: string;
  title: string;
  removed_at_ms: number | null;
  delete_method: string | null;
  restored_at_ms: number | null;
};
type RemovalPage = { items: RemovalEvent[]; total: number };
type PlaylistVideo = {
  event_id: number | null;
  media_id: string;
  source_url: string;
  title: string | null;
  library_item_id: string | null;
  removed_at_ms: number | null;
  restored_at_ms: number | null;
  removed_from_subscription_id: string | null;
  removed_from_title: string | null;
};
type PlaylistPage = { items: PlaylistVideo[]; total: number };
type RestoreSelection = { media_id: string; event_id: number };
type PlaylistResult = { media_id: string; outcome: string; message?: string; queued_jobs_canceled?: number };
type PlaylistReceipt = { results: PlaylistResult[] };
type PlaylistOperation =
  | { kind: "exclude"; mediaIds: string[] }
  | { kind: "restore"; selections: RestoreSelection[] };
type MediaView = SubscriptionMediaView | "removal_log" | "playlist_discovered" | "playlist_excluded";
type MediaRow =
  | { kind: "media"; item: LibraryItem }
  | { kind: "pending"; job: PendingSubscriptionJob }
  | { kind: "removal"; event: RemovalEvent }
  | { kind: "playlist"; video: PlaylistVideo };

function mediaView(value: string): MediaView {
  switch (value) {
    case "pending":
    case "operator_deleted":
    case "removal_log":
    case "playlist_discovered":
    case "playlist_excluded":
      return value;
    default:
      return "available";
  }
}

function toggleSelection(previous: Set<string>, id: string): Set<string> {
  const next = new Set(previous);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

function rowKey(row: MediaRow): string {
  switch (row.kind) {
    case "media": return row.item.id;
    case "pending": return row.job.id;
    case "removal": return String(row.event.id);
    case "playlist": return row.video.event_id === null ? row.video.media_id : `event-${row.video.event_id}`;
  }
}

function acceptedOutcome(operation: PlaylistOperation["kind"], outcome: string) {
  return operation === "exclude" ? outcome === "removed" || outcome === "already_excluded" : outcome === "queued";
}

function playlistFailure(result: PlaylistResult) {
  if (result.message) return result.message;
  switch (result.outcome) {
    case "running": return "Download is running. Stop it before trying again.";
    case "not_in_subscription": return "Video no longer belongs to this subscription.";
    case "invalid_identity": return "Video identity could not be verified.";
    default: return "The request did not complete for this video.";
  }
}

function removalMethod(method: string | null) {
  if (method === "trash") return "Recycle Bin";
  if (method === "permanent") return "Permanent deletion";
  return "Removal method unknown";
}
type SubscriptionMediaProps = {
  subscriptionId: string;
  /** Instagram and TikTok show what is discovered, waiting and removed; their files stay in their galleries. */
  service?: "youtube" | "instagram" | "tiktok";
  revision: number;
  deleteMode: "trash" | "permanent";
  onDeleteModeChange: (value: "trash" | "permanent") => void;
  onOpen: (item: LibraryItem) => Promise<void>;
  onReveal: (item: LibraryItem) => Promise<void>;
  onDelete: (ids: string[]) => Promise<boolean>;
  onRestore: (ids: string[]) => Promise<boolean>;
  hostDownloads?: string;
};

function pendingTitle(job: PendingSubscriptionJob): string {
  if (job.target_title) return job.target_title;
  try {
    const params: unknown = JSON.parse(job.params_json);
    if (params && typeof params === "object" && "url" in params && typeof params.url === "string") return params.url;
  } catch { /* A corrupt historical attempt still keeps its stable identity visible. */ }
  return `Video ${job.id}`;
}

export function SubscriptionMedia({ subscriptionId, service = "youtube", revision, deleteMode, onDeleteModeChange, onOpen, onReveal, onDelete, onRestore, hostDownloads }: SubscriptionMediaProps) {
  const [query, setQuery] = useState("");
  const filesListed = service === "youtube";
  const [view, setView] = useState<MediaView>(filesListed ? "available" : "playlist_discovered");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [selectedExclusions, setSelectedExclusions] = useState<Map<string, number>>(new Map());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [playlistResults, setPlaylistResults] = useState<{ operation: PlaylistOperation["kind"]; results: PlaylistResult[] } | null>(null);
  const [settledQuery, setSettledQuery] = useState("");
  const [reload, setReload] = useState(0);
  useEffect(() => { const timer = setTimeout(() => setSettledQuery(query), 250); return () => clearTimeout(timer); }, [query]);
  const key = JSON.stringify([subscriptionId, query, settledQuery, view, revision, reload]);
  const currentKey = useRef(key);
  currentKey.current = key;
  const selectionView = view === "available" || view === "operator_deleted";
  const playlistView = view === "playlist_discovered" || view === "playlist_excluded";
  const collection = useMemo(() => createLibraryCollection(libraryCollectionReader({ fileStatus: view === "operator_deleted" ? view : "available", query: settledQuery.trim() || null, mediaType: "all", source: "youtube", singleVideoOnly: false, sortBy: "date", direction: "desc", favoriteItemIds: null, sourceSubscriptionId: subscriptionId })), [key]);
  const rows = usePagedRows<MediaRow>({ queryKey: key, enabled: query === settledQuery, pageSize: 200, loadPage: async (offset, limit) => {
    if (playlistView) {
      const page = await invoke<PlaylistPage>("playlist_exclusion_page", { service, subscriptionId, query: settledQuery.trim(), excluded: view === "playlist_excluded", offset, limit });
      return { total: page.total, items: page.items.map((video) => ({ kind: "playlist", video })) };
    }
    if (view === "removal_log") {
      const page = await invoke<RemovalPage>("library_subscription_removal_history", { subscriptionId, query: settledQuery.trim(), offset, limit });
      return { total: page.total, items: page.items.map((event) => ({ kind: "removal", event })) };
    }
    if (view === "pending") {
      const page = await tauriSubscriptionMediaReader.jobs({ subscriptionId, service, query: settledQuery, view, offset, limit });
      return { total: page.filtered_total, items: page.jobs.map((job) => ({ kind: "pending", job })) };
    }
    const page = await collection.loadPage(offset, limit);
    return { total: page.total, items: page.items.map((item) => ({ kind: "media", item })) };
  } });
  usePollingLoop(async () => { if (!rows.loading) { collection.invalidate(); rows.refresh({ preserveRange: true }); } }, { enabled: true, intervalMs: 15_000, initialDelayMs: 15_000 });
  useEffect(() => { setSelected(new Set()); setSelectedExclusions(new Map()); setError(null); setPlaylistResults(null); }, [subscriptionId, query, view]);

  async function selectAll() {
    if (!selectionView && view !== "playlist_discovered") return;
    const capturedKey = key;
    setBusy(true); setError(null);
    try {
      const itemIds = view === "playlist_discovered"
        ? await invoke<string[]>("playlist_exclusion_matching_ids", { service, subscriptionId, query: settledQuery.trim() })
        : await collection.selectAll();
      if (capturedKey === currentKey.current) setSelected(new Set(itemIds));
    } catch (failure) { if (capturedKey === currentKey.current) setError(String(failure)); }
    finally { setBusy(false); }
  }

  async function applyPlaylistOperation(operation: PlaylistOperation) {
    const targetCount = operation.kind === "exclude" ? operation.mediaIds.length : operation.selections.length;
    if (!targetCount || busy) return;
    setBusy(true);
    setError(null);
    setPlaylistResults(null);
    const results: PlaylistResult[] = [];
    let attempted = false;
    try {
      const accepted = operation.kind === "exclude"
        ? await confirm(`Remove ${targetCount} selected videos from automatic downloads across all subscriptions? This keeps existing files and the original playlists. Only an explicit restore can download a removed video again.`, {
            title: "Exclude selected playlist videos", kind: "warning", okLabel: "Exclude videos", cancelLabel: "Cancel",
          })
        : await confirm(`Restore and request downloads for ${targetCount} selected videos? VoxVulgi keeps each exclusion in place until the restore succeeds.`, {
            title: "Restore and redownload", kind: "warning", okLabel: "Restore and redownload", cancelLabel: "Cancel",
          });
      if (!accepted) return;
      for (let offset = 0; offset < targetCount; offset += 500) {
        attempted = true;
        const receipt = operation.kind === "exclude"
          ? await invoke<PlaylistReceipt>("playlist_exclude_selected", { service, subscriptionId, mediaIds: operation.mediaIds.slice(offset, offset + 500) })
          : await invoke<PlaylistReceipt>("playlist_restore_selected", { service, subscriptionId, selections: operation.selections.slice(offset, offset + 500) });
        results.push(...receipt.results);
      }
    } catch (failure) {
      setError(`Could not finish the request. ${results.length} of ${targetCount} entries returned results. ${String(failure)}`);
    } finally {
      if (results.length) {
        setPlaylistResults({ operation: operation.kind, results });
        const completed = new Set(results.filter((result) => acceptedOutcome(operation.kind, result.outcome)).map((result) => result.media_id));
        if (operation.kind === "exclude") setSelected((previous) => new Set([...previous].filter((id) => !completed.has(id))));
        else setSelectedExclusions((previous) => new Map([...previous].filter(([id]) => !completed.has(id))));
      }
      if (attempted) setReload((value) => value + 1);
      setBusy(false);
    }
  }

  async function mutateSelected(restore: boolean) {
    setBusy(true);
    try {
      const succeeded = await (restore ? onRestore(Array.from(selected)) : onDelete(Array.from(selected)));
      if (succeeded) setSelected(new Set());
      setReload((value) => value + 1);
    } finally { setBusy(false); }
  }

  const total = rows.total;
  const loading = rows.loading || query !== settledQuery;
  const historyView = view === "removal_log" || view === "playlist_excluded";
  const rejected = playlistResults?.results.filter((result) => !acceptedOutcome(playlistResults.operation, result.outcome)) ?? [];
  const playlistSelectedCount = view === "playlist_excluded" ? selectedExclusions.size : selected.size;
  return <section className="subscription-media" aria-label="Subscription media and removal history">
    <div className="subscription-tools-primary">
      <input type="search" value={query} disabled={busy} onChange={(event) => setQuery(event.currentTarget.value)} placeholder={historyView ? "Search removal history…" : "Search this subscription’s complete media…"} aria-label={historyView ? "Search removal history" : "Search all subscription media"} data-agent-action-id="subscriptions.media.search" data-agent-effect-class="read_only" data-agent-input-kind="text" />
      <select aria-label="Subscription media lifecycle" value={view} disabled={busy} data-agent-action-id="subscriptions.media.view" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setView(mediaView(event.currentTarget.value))}>
        {filesListed && <option value="available">Downloaded</option>}
        <option value="playlist_discovered">Discovered, not downloaded</option>
        <option value="pending">Downloading and waiting</option>
        <option value="playlist_excluded">Excluded downloads</option>
        {filesListed && <option value="operator_deleted">Deleted files</option>}
        {filesListed && <option value="removal_log">File removal log</option>}
      </select>
      <button type="button" disabled={busy} data-agent-action-id="subscriptions.media.reload" data-agent-effect-class="read_only" onClick={() => setReload((value) => value + 1)}>Reload</button>
    </div>
    {selectionView && <div className="library-selection-toolbar media-collection-selection" aria-label="Subscription video selection actions">
      <span>{selected.size} selected</span>
      <button type="button" disabled={busy || loading || !total} data-agent-action-id="subscriptions.media.select-all" data-agent-effect-class="read_only" onClick={() => void selectAll()}>{loading && !total ? "Select all matches" : `Select all ${total} matches`}</button>

      <button type="button" disabled={busy || !selected.size} data-agent-action-id="subscriptions.media.clear-selection" data-agent-effect-class="read_only" onClick={() => setSelected(new Set())}>Clear</button>
      {view === "available" ? <>
        <label>Delete method <select value={deleteMode} disabled={busy} data-agent-action-id="subscriptions.media.delete-method" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => onDeleteModeChange(event.currentTarget.value === "permanent" ? "permanent" : "trash")}><option value="trash">Recycle Bin (empty it to free space)</option><option value="permanent">Permanent (free space now)</option></select></label>
        <button type="button" disabled={busy || !selected.size} data-agent-action-id="subscriptions.media.ask-delete" data-agent-effect-class="read_only" onClick={() => void mutateSelected(false)}>Delete selected files ({selected.size})</button>
      </> : <button type="button" disabled={busy || !selected.size} onClick={() => void mutateSelected(true)}>Restore and redownload ({selected.size})</button>}
    </div>}
    {view === "available" && selected.size > 0 && <p>Deletion affects the shared file across subscriptions. The library keeps its record and blocks automatic redownload.</p>}
    {playlistView && <div className="library-selection-toolbar media-collection-selection" aria-label="Playlist cleanup selection">
      <span>{playlistSelectedCount} selected</span>
      {view === "playlist_discovered" && <button type="button" disabled={busy || loading || !!rows.error || !total} data-agent-action-id="subscriptions.playlist.select-all" data-agent-effect-class="read_only" onClick={() => void selectAll()}>{loading && !total ? "Select all matches" : `Select all ${total} matches`}</button>}
      <button type="button" disabled={busy || !playlistSelectedCount} data-agent-action-id="subscriptions.playlist.clear-selection" data-agent-effect-class="read_only" onClick={() => { setSelected(new Set()); setSelectedExclusions(new Map()); }}>Clear</button>
      {view === "playlist_discovered"
        ? <button type="button" disabled={busy || !playlistSelectedCount} onClick={() => void applyPlaylistOperation({ kind: "exclude", mediaIds: Array.from(selected) })}>Exclude from downloads ({playlistSelectedCount})</button>
        : <button type="button" disabled={busy || !playlistSelectedCount} onClick={() => void applyPlaylistOperation({ kind: "restore", selections: Array.from(selectedExclusions, ([media_id, event_id]) => ({ media_id, event_id })) })}>Restore and redownload ({playlistSelectedCount})</button>}
    </div>}
    {view === "playlist_discovered" && <p>Exclusions apply across all subscriptions. Existing files and the original playlist stay unchanged.</p>}
    {view === "playlist_excluded" && <p>Automatic downloads stay blocked until an explicit restore succeeds. Restored entries remain in the log.</p>}
    {playlistResults && <div>
      <p role="status">{playlistResults.operation === "exclude" ? "Exclusion" : "Restore"}: {playlistResults.results.length - rejected.length} {playlistResults.operation === "exclude" ? "excluded or already blocked" : "queued"}, {rejected.length} unsuccessful.</p>
      {rejected.length > 0 && <details><summary>Review unsuccessful entries</summary>
        <ul>{rejected.slice(0, 20).map((result) => <li key={result.media_id}>{result.media_id}: {playlistFailure(result)}</li>)}</ul>
        {rejected.length > 20 && <p>{rejected.length - 20} additional unsuccessful entries remain selected.</p>}
      </details>}
    </div>}
    {error && <p role="alert">{error}</p>}
    {rows.error && <p role="alert">{rows.error} <button type="button" onClick={rows.retry}>Retry</button></p>}
    {view === "removal_log" && <p>History includes restored videos. Use Deleted files to restore videos that are still blocked.</p>}
    <p role="status">{loading ? (historyView ? "Loading removal history…" : "Loading subscription media…") : !rows.error && `${total} ${historyView ? "matching removals" : "matching videos"}`}</p>
    <VirtualCollection totalCount={total} getItem={rows.getItem} onRangeChange={rows.ensureRange} loading={loading} getItemKey={rowKey} estimateSize={82} measureRows={historyView || playlistView} resetKey={key} label={view === "playlist_excluded" ? "Playlist exclusion history" : view === "playlist_discovered" ? "Discovered playlist videos" : view === "removal_log" ? "Subscription removal log" : "Complete subscription media"} empty={rows.error ? "Results unavailable." : historyView ? "No removals match this search." : "No media matches this search."} renderItem={(row) => {
      if (row.kind === "playlist") {
        const video = row.video;
        const title = video.title || video.media_id;
        const eventId = video.event_id;
        const canRestore = eventId !== null && video.restored_at_ms === null;
        return <div className="subscription-media-list-row" data-testid={`subscription-playlist-${rowKey(row)}`}>
          {eventId === null && <input type="checkbox" checked={selected.has(video.media_id)} disabled={busy} aria-label={`Select ${title}`} data-agent-action-id={`subscriptions.playlist.select.${video.media_id}`} data-agent-effect-class="read_only" onChange={() => setSelected((previous) => toggleSelection(previous, video.media_id))} />}
          {canRestore && <input type="checkbox" checked={selectedExclusions.get(video.media_id) === eventId} disabled={busy} aria-label={`Select ${title} for restore`} data-agent-action-id={`subscriptions.playlist.restore-selection.${eventId}`} data-agent-effect-class="read_only" onChange={() => setSelectedExclusions((previous) => {
            const next = new Map(previous);
            if (next.get(video.media_id) === eventId) next.delete(video.media_id);
            else next.set(video.media_id, eventId);
            return next;
          })} />}
          <div className="subscription-media-caption">
            <strong>{title}</strong>
            <small>{video.media_id}</small>
            {video.removed_at_ms !== null && <small>Excluded {new Date(video.removed_at_ms).toLocaleString()}{video.removed_from_title ? ` from ${video.removed_from_title}` : ""}</small>}
            {canRestore && <small>Automatic download blocked</small>}
            {video.restored_at_ms !== null && <small>Restored {new Date(video.restored_at_ms).toLocaleString()}</small>}
          </div>
        </div>;
      }
      if (row.kind === "removal") {
        const event = row.event;
        return <div className="subscription-media-list-row">
          <div className="subscription-media-caption">
            <strong>{event.title || event.item_id}</strong>
            <small>{event.removed_at_ms === null ? "Removal date unknown" : `Removed ${new Date(event.removed_at_ms).toLocaleString()}`} · {removalMethod(event.delete_method)}</small>
            <small>{event.restored_at_ms === null ? "No successful restore recorded" : `Restored ${new Date(event.restored_at_ms).toLocaleString()}`}</small>
          </div>
        </div>;
      }
      if (row.kind === "pending") return <div className="subscription-media-list-row"><strong>{pendingTitle(row.job)}</strong><span>{row.job.status === "running" ? "In progress" : "Waiting to download"}</span></div>;
      const item = row.item;
      return <div className="subscription-media-list-row" data-testid={`subscription-media-${item.id}`}>
        <input type="checkbox" checked={selected.has(item.id)} disabled={busy} aria-label={`Select ${item.title || item.media_path}`} data-agent-action-id={`subscriptions.media.select.${item.id}`} data-agent-effect-class="read_only" onChange={() => setSelected((previous) => { const next = new Set(previous); if (next.has(item.id)) next.delete(item.id); else next.add(item.id); return next; })} />
        <div className="subscription-media-caption"><strong>{item.title || item.media_path}</strong><small className="subscription-media-path"><MediaDestination path={item.media_path} hostDownloads={hostDownloads} /></small><small>{item.file_status === "available" ? "Saved" : item.file_status === "delete_pending" ? "Deletion needs review" : "Deleted; automatic redownload blocked"}</small></div>
        {view === "available" && <div className="row"><button type="button" data-agent-action-id={`subscriptions.media.open.${item.id}`} data-agent-effect-class="external_probe" onClick={() => void onOpen(item)}>Open</button><button type="button" data-agent-action-id={`subscriptions.media.folder.${item.id}`} data-agent-effect-class="external_probe" onClick={() => void onReveal(item)}>Folder</button></div>}
      </div>;
    }} />
  </section>;
}
