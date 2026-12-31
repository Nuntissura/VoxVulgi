import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./SubscriptionBrowser.css";
import { VirtualCollection } from "../VirtualCollection";
import { youtubeSubscriptionStatusLabels, type YoutubeSubscriptionStatus } from "./youtubeSubscriptionStatus";

export type SubscriptionBrowserRow = {
  id: string;
  title: string;
  sourceUrl: string;
  kind: string;
  saved: number | null;
  status: YoutubeSubscriptionStatus;
  statusDetail?: string;
};

type SubscriptionBrowserProps = {
  active: boolean;
  rows: readonly SubscriptionBrowserRow[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onOpenGallery: (id: string) => void;
  onEdit: (id: string) => void;
  editDisabled: boolean;
  details: ReactNode;
  summary: ReactNode;
  empty: ReactNode;
};

type SavedThumbnail = {
  subscription_id: string;
  item_id: string | null;
  thumbnail_data_url: string | null;
  status: "cached" | "missing" | "busy" | "too_large" | "unavailable" | "timed_out";
};

export function SubscriptionBrowser({ active, rows, selectedId, onSelect, onOpenGallery, onEdit, editDisabled, details, summary, empty }: SubscriptionBrowserProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const galleryReturnOffset = useRef<number | null>(null);
  const thumbnailCache = useRef(new Map<string, { dataUrl: string | null; retryAt: number }>());
  const thumbnailRequest = useRef<Promise<SavedThumbnail[]> | null>(null);
  const [thumbnailUrls, setThumbnailUrls] = useState<Record<string, string>>({});
  const rowKey = rows.map((row) => row.id).join(",");
  const [visibleRange, setVisibleRange] = useState("");
  useEffect(() => {
    if (!active || galleryReturnOffset.current === null) return;
    const frame = requestAnimationFrame(() => {
      if (scrollRef.current && galleryReturnOffset.current !== null) {
        scrollRef.current.scrollTop = galleryReturnOffset.current;
        galleryReturnOffset.current = null;
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [active]);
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
    <div className="subscription-browser-summary">{summary}</div>
      <VirtualCollection totalCount={rows.length} getItem={(index) => rows[index]} getItemKey={(row) => row.id} estimateSize={78} height="min(70vh, 960px)" resetKey={rowKey} label="Saved subscriptions" enabled={active} className="subscription-browser-scroll" scrollElementRef={(element) => { scrollRef.current = element; }} onRangeChange={(start, end) => setVisibleRange(`${start}:${end}`)} empty={empty} renderItem={(row) => {
        const expanded = row.id === selectedId;
        const openGallery = () => {
          galleryReturnOffset.current = scrollRef.current?.scrollTop ?? null;
          onOpenGallery(row.id);
        };
        const galleryLabel = `Open gallery for ${row.title}`;
        return <div key={row.id} className={`subscription-browser-item${expanded ? " is-expanded" : ""}`} data-testid={`subscription-row-${row.id}`} data-subscription-id={row.id}>
          <div className="subscription-thumbnail-bar">
            <button type="button" className="subscription-bar-thumbnail" aria-label={galleryLabel} data-agent-action-id={`subscriptions.gallery-thumbnail.${row.id}`} data-agent-effect-class="read_only" onClick={openGallery}>{thumbnailUrls[row.id] ? <img src={thumbnailUrls[row.id]} alt="" loading="lazy" onError={() => {
              if (thumbnailCache.current.has(row.id)) thumbnailCache.current.set(row.id, { dataUrl: null, retryAt: Date.now() + 30000 });
              setThumbnailUrls((current) => { const next = { ...current }; delete next[row.id]; return next; });
            }} /> : <span className="subscription-thumbnail-missing" aria-hidden="true"><svg viewBox="0 0 32 24"><rect x="1" y="1" width="30" height="22" rx="3" />{row.kind === "Playlist" ? <path d="M10 7h12M10 12h12M10 17h8" /> : <path d="m13 7 8 5-8 5Z" />}</svg></span>}</button>
            <div className="subscription-bar-caption" title={`${row.title}\n${row.sourceUrl}`}>
              <button type="button" className="subscription-browser-source-title" data-agent-action-id={`subscriptions.gallery-title.${row.id}`} data-agent-effect-class="read_only" onClick={openGallery}>{row.title}</button>
              <small>{row.kind}</small>
            </div>
            <div className="subscription-bar-count">
              <strong>{row.saved?.toLocaleString() ?? "—"}</strong>
              <small>In library</small>
            </div>
            <div className="subscription-bar-state">
              <span className="subscription-bar-status-label" data-status={row.status}>{youtubeSubscriptionStatusLabels[row.status]}</span>
              {row.statusDetail && <small>{row.statusDetail}</small>}
            </div>
            <div className="subscription-bar-actions">
              <button type="button" data-agent-action-id={`subscriptions.gallery.${row.id}`} data-agent-effect-class="read_only" onClick={openGallery}>Open gallery</button>
              <button type="button" disabled={editDisabled} data-agent-action-id={`subscriptions.edit.${row.id}`} data-agent-effect-class="read_only" onClick={() => onEdit(row.id)}>Edit</button>
              <button type="button" aria-label={`${expanded ? "Hide" : "Show"} details for ${row.title}`} aria-expanded={expanded} aria-controls={`subscription-inline-${row.id}`} data-agent-action-id={`subscriptions.select.${row.id}`} data-agent-effect-class="read_only" onClick={() => onSelect(row.id)}>{expanded ? "Hide details" : "Details"}</button>
            </div>
          </div>
          {expanded && <div id={`subscription-inline-${row.id}`} className="subscription-row-details">{details}</div>}
        </div>;
      }} />
  </>;
}
