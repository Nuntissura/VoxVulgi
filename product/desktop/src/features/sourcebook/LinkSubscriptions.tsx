import { useEffect, useState } from "react";
import { FIND_DELAY_MS, SB_IDS, groupDigits, idFor } from "./galleryModel";
import { MAX_LINK_PICKS, listSubscriptions, toSourcebookError, type SourceEntry, type SubscriptionService, type SubscriptionsListAnswer } from "./sourcebookApi";
import { serviceWord } from "./subjectCatalog";

/**
 * WP-0361 "Link a subscription…" (VV-0361-POLICY-008, 009, 022; mock-up state link): a drawer at the right edge
 * inside the Sourcebook frame, its list the only part that scrolls, so the filter, the service buttons and "Link N"
 * stay reachable at the hidden 800 × 600 window. One row per profile link from sourcebook.subscriptions.list (read
 * only); the ticked ones become the subject's sources through sourcebook.source.link, which the page saves.
 */
export const LINK_SERVICES: ReadonlyArray<{ id: "all" | SubscriptionService; label: string }> = [
  { id: "all", label: "All" },
  { id: "youtube", label: "YouTube" },
  { id: "instagram", label: "Instagram" },
  { id: "tiktok", label: "TikTok" },
  { id: "image", label: "Image" },
];

export const LINK_HINT = "Linking starts no download and changes no subscription.";

/** "3 picked of 7 shown." and, when the list was cut, "Showing 2,000 of 2,412; type to narrow." */
export function pickedText(picked: number, shown: number, total: number): string {
  const head = `${groupDigits(picked)} picked of ${groupDigits(shown)} shown.`;
  return total > shown ? `${head} Showing ${groupDigits(shown)} of ${groupDigits(total)}; type to narrow.` : head;
}

export function LinkSubscriptions({ subjectId, onClose, onLink }: {
  subjectId: string;
  onClose: () => void;
  /** Saves the picked profile links; resolves to an error sentence or null (the page then closes the drawer). */
  onLink: (entries: SourceEntry[]) => Promise<string | null>;
}) {
  const [service, setService] = useState<"all" | SubscriptionService>("all");
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [answer, setAnswer] = useState<SubscriptionsListAnswer | null>(null);
  const [error, setError] = useState("");
  const [picks, setPicks] = useState<ReadonlyMap<string, SourceEntry>>(() => new Map());
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(text.trim()), FIND_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [text]);

  useEffect(() => {
    let live = true;
    setError("");
    listSubscriptions(service === "all" ? null : service, query || null, subjectId)
      .then((next) => { if (live) setAnswer(next); })
      .catch((failure: unknown) => { if (live) setError(toSourcebookError(failure).message); });
    return () => { live = false; };
  }, [service, query, subjectId]);

  const rows = answer?.sources ?? [];
  const toggle = (entry: SourceEntry) => setPicks((current) => {
    const next = new Map(current);
    if (next.has(entry.source_key)) next.delete(entry.source_key); else next.set(entry.source_key, entry);
    return next;
  });
  const over = picks.size > MAX_LINK_PICKS;

  async function link() {
    if (!picks.size || over || saving) return;
    setSaving(true);
    const failure = await onLink([...picks.values()]);
    setSaving(false);
    if (failure) setError(failure);
  }

  return <aside className="sb-linkdrawer" aria-label="Link a subscription" data-testid="sb-link-drawer">
    <div className="sb-drawer-head">
      <h2>Link a subscription</h2>
      <button type="button" data-agent-action-id={SB_IDS.linkClose} data-agent-effect-class="read_only" onClick={onClose}>× Close</button>
    </div>
    <input
      type="search"
      className="sb-linkfilter"
      value={text}
      placeholder="Filter by name or link…"
      aria-label="Filter subscriptions"
      data-agent-action-id={SB_IDS.linkFilter}
      data-agent-effect-class="read_only"
      data-agent-input-kind="text"
      onChange={(event) => setText(event.currentTarget.value)}
    />
    <div className="sb-seg sb-linkservices" role="group" aria-label="Service">
      {LINK_SERVICES.map((entry) => <button
        key={entry.id}
        type="button"
        aria-pressed={service === entry.id}
        data-agent-action-id={idFor(SB_IDS.linkService, entry.id)}
        data-agent-effect-class="read_only"
        onClick={() => setService(entry.id)}
      >{entry.label}</button>)}
    </div>
    <ul className="sb-linklist" aria-label="Your subscriptions by profile link" data-testid="sb-link-list">
      {rows.map((entry) => {
        const linked = entry.linked_to.includes(subjectId);
        return <li key={entry.source_key} className={linked ? "sb-linkrow sb-linkrow-on" : "sb-linkrow"} data-testid={`sb-link-row-${entry.source_key}`}>
          {linked
            ? <span className="sb-linkmark" aria-hidden="true">✓</span>
            : <input type="checkbox" checked={picks.has(entry.source_key)} aria-label={`Link ${entry.label}`} data-agent-action-id={idFor(SB_IDS.linkPick, entry.source_key)} data-agent-effect-class="read_only" onChange={() => toggle(entry)} />}
          <span className="sb-linktext">
            <strong>{entry.label}</strong>
            <span className="sb-mono">{entry.profile_link}</span>
            {entry.twice ? <span className="sb-twice">subscribed twice</span> : null}
          </span>
          <span className="sb-linkside">{serviceWord(entry.service)}{linked ? <span className="sb-linked">Linked</span> : null}</span>
        </li>;
      })}
      {answer && !rows.length ? <li className="sb-pophint">{query || service !== "all" ? "Nothing matches." : "There are no subscriptions yet. Subscribe on the archiver pages first."}</li> : null}
      {!answer && !error ? <li className="sb-pophint">Loading…</li> : null}
    </ul>
    <div className="sb-linkfoot">
      {error ? <span className="sb-say sb-say-stop" role="alert">{error}</span> : null}
      {over ? <span className="sb-say sb-say-warn">At most {groupDigits(MAX_LINK_PICKS)} sources at once.</span> : null}
      <span className="sb-muted">{pickedText(picks.size, rows.length, answer?.total ?? rows.length)} {LINK_HINT}</span>
      <button type="button" className="btn-primary" disabled={!picks.size || over || saving} data-agent-action-id={SB_IDS.linkConfirm} data-agent-effect-class="reversible_state_change" onClick={() => void link()}>{saving ? "Linking…" : `Link ${groupDigits(picks.size)}`}</button>
    </div>
  </aside>;
}
