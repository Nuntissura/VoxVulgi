import { useEffect, useState } from "react";
import { FIND_DELAY_MS, SB_IDS, groupDigits, idFor } from "./galleryModel";
import { MAX_LINK_PICKS, toSourcebookError } from "./sourcebookApi";
import { SOURCE_WORDS, depthServiceWord, handleOf, linkPicksText, readOutOfReach, type OutOfReachAnswer, type OutOfReachSource } from "./coloursApi";

/**
 * WP-0363 "Link accounts from an old job…" (VV-0363-POLICY-013; decisions out-of-reach, subject-page, mockup; mock-up states
 * subject-pick, subject-pick-empty): a drawer placed like LinkSubscriptions.tsx, outside .sb-subject-page, its list the only part
 * that scrolls. It reads sourcebook.depth.out_of_reach for this subject; an account already linked to the subject shows ticked,
 * disabled and "Linked already" and is not counted in Link N. The page saves the picks through sourcebook.source.link.
 */
export function LinkOutOfReach({ subjectId, onClose, onLink }: {
  subjectId: string;
  onClose: () => void;
  /** Links the picked accounts; resolves to an error sentence or null (the page then closes the drawer). */
  onLink: (entries: OutOfReachSource[]) => Promise<string | null>;
}) {
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [answer, setAnswer] = useState<OutOfReachAnswer | null>(null);
  const [error, setError] = useState("");
  const [picks, setPicks] = useState<ReadonlyMap<string, OutOfReachSource>>(() => new Map());
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(text.trim()), FIND_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [text]);

  useEffect(() => {
    let live = true;
    setError("");
    readOutOfReach(subjectId, query || null)
      .then((next) => { if (live) setAnswer(next); })
      .catch((failure: unknown) => { if (live) setError(toSourcebookError(failure).message); });
    return () => { live = false; };
  }, [query, subjectId]);

  const rows = answer?.sources ?? [];
  const toggle = (entry: OutOfReachSource) => setPicks((current) => {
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

  return <aside className="sb-linkdrawer sb-oordrawer" aria-label={SOURCE_WORDS.oor_title} data-testid="sb-oor-drawer">
    <div className="sb-drawer-head">
      <h2>{SOURCE_WORDS.oor_title}</h2>
    </div>
    <input
      type="search"
      className="sb-linkfilter"
      value={text}
      placeholder={SOURCE_WORDS.oor_filter}
      aria-label={SOURCE_WORDS.oor_filter}
      data-agent-action-id={SB_IDS.oorFilter}
      data-agent-effect-class="read_only"
      data-agent-input-kind="text"
      onChange={(event) => setText(event.currentTarget.value)}
    />
    {answer && !answer.total && !query
      ? <p className="sb-oor-empty" data-testid="sb-oor-empty">{SOURCE_WORDS.oor_empty}</p>
      : <ul className="sb-linklist sb-oor-list" aria-label={SOURCE_WORDS.oor_title} data-testid="sb-oor-list">
        {rows.map((entry) => <li key={entry.source_key} data-source-key={entry.source_key}>
          <input type="checkbox" checked={entry.linked || picks.has(entry.source_key)} disabled={entry.linked} aria-label={handleOf(entry)}
            data-agent-action-id={idFor(SB_IDS.oorPick, entry.source_key)} data-agent-effect-class="read_only" onChange={() => toggle(entry)} />
          <span className="sb-oor-h">{handleOf(entry)}</span>
          <span className="sb-oor-t">{depthServiceWord(entry.service)}</span>
          {entry.linked ? <span className="sb-oor-lk">{SOURCE_WORDS.oor_already}</span> : null}
        </li>)}
        {answer && !rows.length ? <li className="sb-pophint">Nothing matches.</li> : null}
        {!answer && !error ? <li className="sb-pophint">Loading…</li> : null}
      </ul>}
    <div className="sb-linkfoot">
      {error ? <span className="sb-say sb-say-stop" role="alert">{error}</span> : null}
      {over ? <span className="sb-say sb-say-warn">At most {groupDigits(MAX_LINK_PICKS)} sources at once.</span> : null}
      <button type="button" className="btn-primary" disabled={!picks.size || over || saving} data-agent-action-id={SB_IDS.oorConfirm} data-agent-effect-class="reversible_state_change"
        onClick={() => void link()}>{linkPicksText(picks.size)}</button>
      <button type="button" data-agent-action-id={SB_IDS.oorClose} data-agent-effect-class="read_only" onClick={onClose}>{SOURCE_WORDS.oor_close}</button>
    </div>
  </aside>;
}
