import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import "./SubscriptionStatusScreen.css";
import type { YoutubeSubscriptionOverview } from "./youtubeSubscriptionStatus";

type StatusBreakdown = { key: string; label: string; count: number; whoActs: "you" | "app" };

export type SubscriptionStatusScreenProps = {
  known: boolean;
  loadingFailed: boolean;
  total: number;
  eligible: number;
  queue: YoutubeSubscriptionOverview | null;
  queueError: boolean;
  needsYourAction: number;
  appIsRetrying: number;
  lastSyncLabel: string;
  breakdown: readonly StatusBreakdown[];
  activeFilter: string | null;
  onFilter: (value: string | null) => void;
  summaryError: string | null;
  projectionNotice: string | null;
};

export function SubscriptionStatusScreen(props: SubscriptionStatusScreenProps) {
  const [host, setHost] = useState<HTMLElement | null>(null);
  const [detailsOpen, setDetailsOpen] = useState(false);
  useEffect(() => { setHost(document.getElementById("voxvulgi-module-status")); }, []);
  if (!host) return null;
  const filter = (key: string) => props.onFilter(props.activeFilter === key ? null : key);
  return createPortal(
    <section className="subscription-status-screen" aria-label="Subscription status display" data-testid="subscription-status-screen">
      <div className="subscription-status-screen-title">Video Archiver · Subscriptions</div>
      <div className="subscription-status-screen-content">
        {props.known ? <>
          <div className="subscription-status-screen-summary">
            <span><strong>{props.total.toLocaleString()}</strong> saved · {props.eligible.toLocaleString()} enabled</span>
            <span className="subscription-status-screen-sync">Last check {props.lastSyncLabel}</span>
          </div>
          <div className="subscription-status-screen-actions">
            <div className="subscription-status-screen-filters">
            {props.needsYourAction > 0 && <button type="button" className="status-screen-attention" aria-pressed={props.activeFilter === "__you__"} data-agent-action-id="subscriptions.status.needs-action" data-agent-effect-class="read_only" onClick={() => filter("__you__")}><span aria-hidden="true">!</span> {props.needsYourAction} need attention</button>}
            {props.appIsRetrying > 0 && <button type="button" aria-pressed={props.activeFilter === "__app__"} data-agent-action-id="subscriptions.status.retrying" data-agent-effect-class="read_only" onClick={() => filter("__app__")}>{props.appIsRetrying} retrying automatically</button>}
            {props.activeFilter && <button type="button" data-agent-action-id="subscriptions.status.clear-filter" data-agent-effect-class="read_only" onClick={() => props.onFilter(null)}>Show all</button>}
            </div>
            {props.breakdown.length > 0 && <button type="button" className="subscription-status-screen-toggle" aria-expanded={detailsOpen} aria-controls="subscription-status-breakdown" data-agent-action-id="subscriptions.status.details-toggle" data-agent-effect-class="read_only" onClick={() => setDetailsOpen((open) => !open)}><span aria-hidden="true">{detailsOpen ? "▾" : "▸"}</span> Details</button>}
          </div>
          {detailsOpen && props.breakdown.length > 0 && <div id="subscription-status-breakdown" className="subscription-status-screen-breakdown">{props.breakdown.map((entry) => <button key={entry.key} type="button" aria-pressed={props.activeFilter === entry.key} data-agent-action-id={`subscriptions.status.filter.${entry.key.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`} data-agent-effect-class="read_only" onClick={() => filter(entry.key)}><strong>{entry.count}</strong> {entry.label}<small>{entry.whoActs === "app" ? "App is handling this" : "Your action needed"}</small></button>)}</div>}
        </> : <p role="status">{props.loadingFailed ? "Could not load subscription status. Retrying…" : "Loading subscription status…"}</p>}
        {props.queue ? <dl className="subscription-status-screen-queue" aria-label="YouTube queue counts">
          <div><dt>Checks waiting</dt><dd>{props.queue.checks_queued.toLocaleString()}</dd></div>
          <div><dt>Checking</dt><dd>{props.queue.checks_running.toLocaleString()}</dd></div>
          <div><dt>Videos waiting</dt><dd>{props.queue.downloads_queued.toLocaleString()}</dd></div>
          <div><dt>Downloads running</dt><dd>{props.queue.downloads_running.toLocaleString()}</dd></div>
        </dl> : <p role="status">{props.queueError ? "Queue counts unavailable" : "Reading queue counts…"}</p>}
        {props.queue && props.queueError && <p role="status" className="subscription-status-screen-notice">Last confirmed queue counts</p>}
        {props.summaryError && <p role="status" className="subscription-status-screen-notice">Last confirmed subscription summary</p>}
        {props.projectionNotice && <p role="status" data-testid="library-subscription-projection-state" className="subscription-status-screen-notice">{props.projectionNotice}</p>}
      </div>
    </section>, host,
  );
}
