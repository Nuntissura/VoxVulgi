import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./SubscriptionBrowser.css";
import { VirtualCollection } from "../VirtualCollection";

export type SubscriptionBrowserRow = {
  id: string;
  title: string;
  sourceUrl: string;
  provider: string;
  kind: string;
  saved: number;
  indexed: number | null;
  status: ReactNode;
  statusDetail: string;
  statusTitle: string;
  thumbnail?: ReactNode;
  providerMark?: ReactNode;
  folderPending: boolean;
};

type SubscriptionBrowserProps = {
  active: boolean;
  rows: readonly SubscriptionBrowserRow[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onOpenFolder: (id: string) => void;
  details: ReactNode;
  summary: ReactNode;
  tools: ReactNode;
  footer: ReactNode;
  empty: ReactNode;
  selectedOutsidePage: boolean;
  matchingCount: number | null;
};

type SavedThumbnail = {
  subscription_id: string;
  item_id: string | null;
  thumbnail_data_url: string | null;
  status: "cached" | "missing" | "busy" | "too_large" | "unavailable" | "timed_out";
};

export function SubscriptionBrowser({ active, rows, selectedId, onSelect, onOpenFolder, details, summary, tools, footer, empty, selectedOutsidePage, matchingCount }: SubscriptionBrowserProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const thumbnailCache = useRef(new Map<string, { dataUrl: string | null; retryAt: number }>());
  const thumbnailRequest = useRef<Promise<SavedThumbnail[]> | null>(null);
  const [thumbnailUrls, setThumbnailUrls] = useState<Record<string, string>>({});
  const rowKey = rows.map((row) => row.id).join(",");
  const [visibleRange, setVisibleRange] = useState("");
  useEffect(() => {
    const root = scrollRef.current;
    if (!root || !active) return;
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const visible = new Set<string>();
    const schedule = (delay = 100) => {
      if (!alive) return;
      clearTimeout(timer);
      timer = setTimeout(() => { void loadVisible(); }, delay);
    };
    const loadVisible = async () => {
      if (!alive) return;
      if (thumbnailRequest.current) {
        try { await thumbnailRequest.current; } catch { /* The owning request records its failure. */ }
        schedule();
        return;
      }
      const now = Date.now();
      const ids = [...visible].filter((id) => (thumbnailCache.current.get(id)?.retryAt ?? 0) <= now).slice(0, 24);
      if (!ids.length) { if (visible.size) schedule(30000); return; }
      const flight = invoke<SavedThumbnail[]>("youtube_subscriptions_thumbnail_batch", { subscriptionIds: ids });
      thumbnailRequest.current = flight;
      try {
        const result = await flight;
        if (!alive) return;
        for (const id of ids) thumbnailCache.current.set(id, { dataUrl: null, retryAt: Date.now() + 30000 });
        for (const entry of result) {
          if (!ids.includes(entry.subscription_id)) continue;
          const dataUrl = entry.status === "cached" ? entry.thumbnail_data_url : null;
          thumbnailCache.current.set(entry.subscription_id, { dataUrl, retryAt: dataUrl ? Number.POSITIVE_INFINITY : Date.now() + 30000 });
        }

      } catch {
        if (!alive) return;
        for (const id of ids) thumbnailCache.current.set(id, { dataUrl: null, retryAt: Date.now() + 30000 });
      } finally {
        if (thumbnailRequest.current === flight) thumbnailRequest.current = null;
        if (alive) {
          while (thumbnailCache.current.size > 64) {
            const candidate = [...thumbnailCache.current.keys()].find((id) => !visible.has(id)) ?? thumbnailCache.current.keys().next().value;
            if (candidate == null) break;
            thumbnailCache.current.delete(candidate);
          }
          const urls: Record<string, string> = {};
          for (const [id, cached] of thumbnailCache.current) if (cached.dataUrl) urls[id] = cached.dataUrl;
          setThumbnailUrls(urls);
        }
        schedule();
      }
    };
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const id = entry.target.getAttribute("data-subscription-id");
        if (id) { if (entry.isIntersecting) visible.add(id); else visible.delete(id); }
      }
      schedule();
    }, { root, rootMargin: "100px 0px" });
    root.querySelectorAll("[data-subscription-id]").forEach((element) => observer.observe(element));
    return () => { alive = false; clearTimeout(timer); observer.disconnect(); };
  }, [rowKey, active, visibleRange]);
  return <>
    <div className="subscription-browser-toolbar">
      <div className="subscription-browser-summary">{summary}{matchingCount != null && <small>{matchingCount} matching subscriptions · Use the info button for details</small>}</div>
      <div className="subscription-browser-tools">{tools}</div>
    </div>
    {selectedOutsidePage && <div role="status" className="subscription-browser-page-note">Selected subscription kept visible outside the current filter.</div>}
      <VirtualCollection totalCount={rows.length} getItem={(index) => rows[index]} getItemKey={(row) => row.id} estimateSize={92} height="min(64vh, 760px)" resetKey={rowKey} label="Saved subscriptions" enabled={active} className="subscription-browser-scroll" scrollElementRef={(element) => { scrollRef.current = element; }} onRangeChange={(start, end) => setVisibleRange(`${start}:${end}`)} empty={empty} renderItem={(row, index) => {
        const expanded = row.id === selectedId;
        return <div key={row.id} className={`subscription-browser-item${index % 2 ? " is-alternate" : ""}${expanded ? " is-expanded" : ""}`} data-testid={`subscription-row-${row.id}`} data-subscription-id={row.id}>
          <div className="subscription-thumbnail-bar">
            <div className="subscription-bar-thumbnail">{row.thumbnail ?? (thumbnailUrls[row.id] ? <img src={thumbnailUrls[row.id]} alt="" loading="lazy" onError={() => {
              if (thumbnailCache.current.has(row.id)) thumbnailCache.current.set(row.id, { dataUrl: null, retryAt: Date.now() + 30000 });
              setThumbnailUrls((current) => { const next = { ...current }; delete next[row.id]; return next; });
            }} /> : <span className="subscription-thumbnail-missing" role="img" aria-label="Thumbnail preview not loaded"><svg viewBox="0 0 32 24" aria-hidden="true"><rect x="1" y="1" width="30" height="22" rx="3" /><path d="m13 7 8 5-8 5Z" /></svg></span>)}</div>
            <div className="subscription-bar-caption" title={`${row.title}\n${row.sourceUrl}`}>
              <strong className="subscription-browser-source-title">{row.title}</strong>
              <div className="subscription-bar-metadata"><span className="subscription-browser-provider">{row.providerMark ?? row.provider}</span><span>{row.kind}</span><span>{row.saved} saved{row.indexed != null ? ` · ${row.indexed} indexed` : ""}</span></div>
              <div className="subscription-bar-state" title={row.statusTitle}>{row.status}{row.statusDetail && <span>{row.statusDetail}</span>}</div>
            </div>
            <div className="subscription-bar-actions">
              <button type="button" className="subscription-folder-button" disabled={row.folderPending} data-agent-action-id={`subscriptions.folder.${row.id}`} data-agent-effect-class="external_probe" onClick={() => onOpenFolder(row.id)} title={`Open folder for ${row.title}`}>
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6h7l2 2h9v12H3Z" /><path d="M3 6V4h7l2 2" /></svg><span>{row.folderPending ? "Opening…" : "Open folder"}</span>
              </button>
              <button type="button" className="subscription-info-button" aria-label={`${expanded ? "Hide" : "Show"} details for ${row.title}`} aria-expanded={expanded} aria-controls={`subscription-inline-${row.id}`} data-agent-action-id={`subscriptions.select.${row.id}`} data-agent-effect-class="read_only" onClick={() => onSelect(row.id)} title={expanded ? "Hide information" : "More information"}>
                <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M12 10v7" /><circle cx="12" cy="6.5" r=".7" /></svg>
              </button>
            </div>
          </div>
          {expanded && <div id={`subscription-inline-${row.id}`} className="subscription-row-details">{details}</div>}
        </div>;
      }} />
    {footer && <div className="subscription-browser-footer">{footer}</div>}
  </>;
}
