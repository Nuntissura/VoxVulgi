import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { confirm } from "@tauri-apps/plugin-dialog";
import { usePollingLoop } from "../../lib/activity";
import { SubscriptionEntry } from "./SubscriptionEntry";
import { SubscriptionTools } from "./SubscriptionTools";
import { SubscriptionStopButton } from "./SubscriptionStopButton";
import { SubscriptionWaitLine } from "./SubscriptionWaitLine";
import { VirtualCollection } from "../VirtualCollection";
import "./CompleteRecordLists.css";
import "./ArchiverWorkspace.css";

type ImageSourceKind = "web" | "pinterest";
type ImageSubscription = {
  id: string;
  title: string;
  source_url: string;
  source_kind: ImageSourceKind;
  output_dir_override: string | null;
  active: boolean;
  refresh_interval_minutes: number;
  max_pages: number;
  delay_ms: number;
  allow_cross_domain: boolean;
  follow_content_links: boolean;
  skip_url_keywords: string[];
  last_job_id: string | null;
  last_job_status: string | null;
  last_queued_at_ms: number | null;
  last_success_at_ms: number | null;
  last_error: string | null;
  next_allowed_refresh_at_ms: number | null;
  consecutive_failures: number;
  attention_reason?: string | null;
  stopped_at_ms?: number | null;
};

type ImageSubscriptionsProps = { visible: boolean; defaultFolder: string; activity: ReactNode };

export function ImageSubscriptions({ visible, defaultFolder, activity }: ImageSubscriptionsProps) {
  const [rows, setRows] = useState<ImageSubscription[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [search, setSearch] = useState("");
  const [status, setStatus] = useState("all");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editingId, setEditingId] = useState<string | null>(null);
  const [sourceUrl, setSourceUrl] = useState("");
  const [title, setTitle] = useState("");
  const [sourceKind, setSourceKind] = useState<ImageSourceKind>("web");
  const [sourceKindChosen, setSourceKindChosen] = useState(false);
  const [active, setActive] = useState(true);
  const [interval, setInterval] = useState(360);
  const [maxPages, setMaxPages] = useState(1500);
  const [delayMs, setDelayMs] = useState(350);
  const [outputDir, setOutputDir] = useState("");
  const [crossDomain, setCrossDomain] = useState(false);
  const [followLinks, setFollowLinks] = useState(false);
  const [skipKeywords, setSkipKeywords] = useState("");

  const refresh = useCallback(async () => {
    const saved = await invoke<ImageSubscription[]>("image_subscriptions_list");
    setRows(saved);
    setLoaded(true);
    setRefreshError(null);
  }, []);

  useEffect(() => {
    if (!visible) return;
    let stale = false;
    void invoke<ImageSubscription[]>("image_subscriptions_list").then((saved) => {
      if (!stale) { setRows(saved); setLoaded(true); setRefreshError(null); }
    }).catch((failure) => { if (!stale) { setRefreshError(String(failure)); setLoaded(false); } });
    return () => { stale = true; };
  }, [visible]);

  usePollingLoop(async () => {
    try { await refresh(); }
    catch (failure) { setRefreshError(String(failure)); }
  }, { enabled: visible, intervalMs: 15_000, initialDelayMs: 15_000 });

  const matching = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    return rows.filter((row) => (!query || [row.title, row.source_url, row.output_dir_override ?? "", row.last_error ?? ""].some((value) => value.toLocaleLowerCase().includes(query))) && (status === "all" || (status === "active" ? row.active : !row.active)));
  }, [rows, search, status]);

  function clearEditor() {
    setEditingId(null); setSourceUrl(""); setTitle(""); setSourceKind("web"); setSourceKindChosen(false); setActive(true);
    setInterval(360); setMaxPages(1500); setDelayMs(350); setOutputDir("");
    setCrossDomain(false); setFollowLinks(false); setSkipKeywords("");
  }

  function edit(row: ImageSubscription) {
    setEditingId(row.id); setSourceUrl(row.source_url); setTitle(row.title); setSourceKind(row.source_kind); setSourceKindChosen(true);
    setActive(row.active); setInterval(row.refresh_interval_minutes); setMaxPages(row.max_pages);
    setDelayMs(row.delay_ms); setOutputDir(row.output_dir_override ?? "");
    setCrossDomain(row.allow_cross_domain); setFollowLinks(row.follow_content_links);
    setSkipKeywords(row.skip_url_keywords.join(", "));
  }

  function changeSourceUrl(value: string) {
    setSourceUrl(value);
    if (editingId || sourceKindChosen) return;
    try {
      const host = new URL(value.trim()).hostname.toLowerCase();
      const pinterest = host === "pinterest.com" || host.endsWith(".pinterest.com");
      setSourceKind(pinterest ? "pinterest" : "web");
      setCrossDomain(pinterest);
      setFollowLinks(pinterest);
    } catch { /* Keep the current choices while a URL is incomplete. */ }
  }

  async function save(check: boolean) {
    setBusy(true); setError(null); setNotice(null);
    try {
      const saved = await invoke<ImageSubscription>("image_subscriptions_upsert", { subscription: {
        id: editingId, title: title.trim(), source_url: sourceUrl.trim(), source_kind: sourceKind,
        output_dir_override: outputDir.trim() || null, active, refresh_interval_minutes: interval,
        max_pages: maxPages, delay_ms: delayMs, allow_cross_domain: crossDomain,
        follow_content_links: followLinks, skip_url_keywords: skipKeywords.split(/[,\n]+/).map((value) => value.trim()).filter(Boolean),
      } });
      clearEditor();
      setRows((current) => [...current.filter((row) => row.id !== saved.id), saved]);
      setNotice(`Saved image source: ${saved.title}.`);
      if (check && !editingId) {
        try {
          const queued = await invoke<{ id: string }[]>("image_subscriptions_queue_one", { id: saved.id });
          setNotice(queued.length ? `Subscribed to ${saved.title}. Source check queued.` : `Saved ${saved.title}. Its existing check is already queued or running.`);
        } catch (failure) {
          setError(`Source saved, but its first check could not start: ${String(failure)}. Use Check now to retry.`);
        }
      }
      await refresh();
    } catch (failure) { setError(String(failure)); }
    finally { setBusy(false); }
  }

  async function checkSources(ids: string[]) {
    if (!ids.length) return;
    setBusy(true); setError(null); setNotice(null);
    let checked = 0;
    const failures: string[] = [];
    for (const id of ids) {
      try { await invoke("image_subscriptions_queue_one", { id }); checked += 1; }
      catch (failure) { failures.push(String(failure)); }
    }
    setNotice(`Check requested for ${checked} image sources${failures.length ? `; ${failures.length} could not be queued` : ""}.`);
    if (failures.length) setError(failures.join("\n"));
    try { await refresh(); } catch (failure) { setError(String(failure)); }
    setBusy(false);
  }

  async function archiveSources(ids: string[]) {
    if (!ids.length || !await confirm(`Stop checking ${ids.length} selected image source${ids.length === 1 ? "" : "s"}? Saved files, metadata and download history are kept.`, { title: "Archive image sources", kind: "warning", okLabel: "Archive sources", cancelLabel: "Cancel" })) return;
    setBusy(true); setError(null);
    try {
      for (const id of ids) await invoke("image_subscriptions_archive", { id });
      setSelected(new Set());
      setNotice(`Archived ${ids.length} image sources. Saved media is kept.`);
      await refresh();
    } catch (failure) { setError(String(failure)); }
    finally { setBusy(false); }
  }

  async function checkDue() {
    setBusy(true); setError(null);
    try {
      const queued = await invoke<{ id: string }[]>("image_subscriptions_queue_due");
      setNotice(`Queued ${queued.length} due image source checks.`);
      await refresh();
    } catch (failure) { setError(String(failure)); }
    finally { setBusy(false); }
  }

  return <section className="image-subscriptions" aria-label="Recurring image sources" data-testid="image-subscriptions">
    <SubscriptionEntry sourceUrl={sourceUrl} onSourceUrlChange={changeSourceUrl} editing={editingId !== null} busy={busy} onSubmit={() => void save(editingId === null)} onSaveOnly={() => void save(false)} onClear={clearEditor} actionPrefix="archiver.images.subscription" sourceLabel="Paste an image page or board link" placeholder="https://example.com/gallery or a Pinterest board link" primaryLabel="Subscribe & check" description="Check the source on a schedule and save new images. Each check respects the page limit; already saved or deleted images stay skipped.">
      <div className="row">
        <label className="archiver-optional-name">Name (optional)<input value={title} data-agent-action-id="archiver.images.subscription.title" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setTitle(event.currentTarget.value)} /></label>
        <label>Source type <select value={sourceKind} data-agent-action-id="archiver.images.subscription.source-kind" data-agent-effect-class="reversible_state_change" data-agent-input-kind="select" disabled={busy} onChange={(event) => { const kind = event.currentTarget.value === "pinterest" ? "pinterest" : "web"; setSourceKindChosen(true); setSourceKind(kind); setCrossDomain(kind === "pinterest"); setFollowLinks(kind === "pinterest"); }}><option value="web">Web page</option><option value="pinterest">Pinterest board</option></select></label>
        <label><input type="checkbox" checked={active} data-agent-action-id="archiver.images.subscription.active" data-agent-effect-class="reversible_state_change" disabled={busy} onChange={(event) => setActive(event.currentTarget.checked)} /> Active</label>
      </div>
      <div className="row">
        <label>Check every (hours) <input type="number" min={1 / 12} max={168} step="any" value={interval / 60} data-agent-action-id="archiver.images.subscription.interval-hours" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setInterval(Math.round(Number(event.currentTarget.value) * 60))} /></label>
        <label>Page limit per check <input type="number" min={1} max={5000} value={maxPages} data-agent-action-id="archiver.images.subscription.max-pages" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setMaxPages(Number(event.currentTarget.value))} /></label>
        <label>Wait between pages (ms) <input type="number" min={0} max={10000} value={delayMs} data-agent-action-id="archiver.images.subscription.delay-ms" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setDelayMs(Number(event.currentTarget.value))} /></label>
      </div>
      <label className="archiver-optional-name">Save to folder <input value={outputDir} data-agent-action-id="archiver.images.subscription.output-dir" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setOutputDir(event.currentTarget.value)} placeholder={defaultFolder || "Default image folder"} /></label>
      <div className="row">
        <label><input type="checkbox" checked={crossDomain} data-agent-action-id="archiver.images.subscription.cross-domain" data-agent-effect-class="reversible_state_change" disabled={busy} onChange={(event) => setCrossDomain(event.currentTarget.checked)} /> Follow other domains</label>
        <label><input type="checkbox" checked={followLinks} data-agent-action-id="archiver.images.subscription.follow-links" data-agent-effect-class="reversible_state_change" disabled={busy} onChange={(event) => setFollowLinks(event.currentTarget.checked)} /> Follow linked galleries</label>
      </div>
      <label className="archiver-optional-name">Skip URL keywords <input value={skipKeywords} data-agent-action-id="archiver.images.subscription.skip-keywords" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" disabled={busy} onChange={(event) => setSkipKeywords(event.currentTarget.value)} placeholder="Comma-separated words" /></label>
    </SubscriptionEntry>
    {notice && <p role="status" className="archiver-notice">{notice}</p>}
    {error && <p role="alert" className="error">{error}</p>}
    {refreshError && <p role="alert" className="error">Saved image sources could not refresh: {refreshError}. Use Reload sources to retry.</p>}
    {activity}
    <SubscriptionTools searchActionId="archiver.images.subscription.search" search={search} onSearchChange={(value) => { setSearch(value); setSelected(new Set()); }} busy={busy} actions={<button type="button" disabled={busy || !loaded} data-agent-action-id="archiver.images.subscription.check-due" data-agent-effect-class="reversible_state_change" onClick={() => void checkDue()}>Check due sources</button>}>
      <label>Show <select value={status} data-agent-action-id="archiver.images.subscription.filter-status" data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => { setStatus(event.currentTarget.value); setSelected(new Set()); }}><option value="all">All sources</option><option value="active">Active sources</option><option value="archived">Archived sources</option></select></label>
      <button type="button" disabled={busy} data-agent-action-id="archiver.images.subscription.reload" data-agent-effect-class="read_only" onClick={() => void refresh().catch((failure) => setError(String(failure)))}>Reload sources</button>
    </SubscriptionTools>
    <div className="library-selection-toolbar" aria-label="Image source selection actions">
      <span>{selected.size} selected · {matching.length} matching sources</span>
      <button type="button" disabled={busy || !matching.length} data-agent-action-id="archiver.images.subscription.select-all" data-agent-effect-class="read_only" onClick={() => setSelected(new Set(matching.map((row) => row.id)))}>Select all matches</button>
      <button type="button" disabled={busy || !selected.size} data-agent-action-id="archiver.images.subscription.clear-selection" data-agent-effect-class="read_only" onClick={() => setSelected(new Set())}>Clear</button>
      <button type="button" disabled={busy || !selected.size} data-agent-action-id="archiver.images.subscription.check-selected" data-agent-effect-class="reversible_state_change" onClick={() => void checkSources(Array.from(selected))}>Check selected</button>
      <button type="button" disabled={busy || !selected.size} onClick={() => void archiveSources(Array.from(selected))}>Archive selected sources</button>
    </div>
    {!loaded && !refreshError ? <p role="status">Reading saved image sources…</p> : null}
    <div role="table" aria-label="Saved image sources" className="complete-image-sources">
      <div role="row" className="complete-image-source-row complete-record-header"><span role="columnheader">Select</span><span role="columnheader">Source</span><span role="columnheader">Status</span><span role="columnheader">Last saved</span><span role="columnheader">Actions</span></div>
      <VirtualCollection totalCount={matching.length} getItem={(index) => matching[index]} getItemKey={(row) => row.id} resetKey={`${search}:${status}`} label="All matching image sources" testId="image-source-list" estimateSize={92} enabled={visible} empty={loaded ? "No saved image sources match this search." : "Reading saved image sources…"} renderItem={(row) => <div role="row" className="complete-image-source-row" key={row.id} data-testid={`image-source-${row.id}`}>
        <div role="cell"><input type="checkbox" checked={selected.has(row.id)} data-agent-action-id={`archiver.images.subscription.select.${row.id}`} data-agent-effect-class="read_only" aria-label={`Select ${row.title}`} onChange={() => setSelected((current) => { const next = new Set(current); if (next.has(row.id)) next.delete(row.id); else next.add(row.id); return next; })} /></div>
        <div role="cell"><strong>{row.title}</strong><div className="image-source-url" title={row.source_url}>{row.source_url}</div><SubscriptionWaitLine sub={row} testId={`subscription-wait-${row.id}`} /></div>
        <div role="cell">{!row.active ? "Archived" : row.stopped_at_ms ? "Stopped" : row.last_job_status === "running" ? "Checking and saving images" : row.last_job_status === "queued" ? "Waiting to check" : row.last_job_status === "failed" ? "Check failed" : row.last_job_status === "canceled" ? "Check stopped" : row.last_success_at_ms ? "Last run finished" : "Not checked yet"}{row.last_error && <details><summary>Check error</summary>{row.last_error}</details>}</div>
        <div role="cell">{row.last_success_at_ms ? new Date(row.last_success_at_ms).toLocaleString() : "Never"}</div>
        <div role="cell"><details><summary>Actions</summary><div className="image-source-actions">
          <SubscriptionStopButton lane="image" id={row.id} title={row.title} stopped={Boolean(row.stopped_at_ms)} busy={busy} onDone={(text) => { setNotice(text); void refresh().catch((failure) => setError(String(failure))); }} onError={setError} />
          <button type="button" disabled={busy || !row.active || Boolean(row.stopped_at_ms)} data-agent-action-id={`archiver.images.subscription.check.${row.id}`} data-agent-effect-class="reversible_state_change" onClick={() => void checkSources([row.id])}>Check now</button>
          <button type="button" disabled={busy} data-agent-action-id={`archiver.images.subscription.edit.${row.id}`} data-agent-effect-class="read_only" onClick={() => edit(row)}>Edit</button>
          <button type="button" disabled={busy || !row.active} onClick={() => void archiveSources([row.id])}>Archive source</button>
        </div></details></div>
      </div>} />
    </div>
    <p role="status">{matching.length} matching sources</p>
  </section>;
}
