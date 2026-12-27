import { memo, useEffect, useRef, useState } from "react";
import { SB_IDS } from "./galleryModel";
import { SearchKeys } from "./SearchKeys";
import { dayTimeText } from "./subjectCatalog";
import { sourcebookInvoke, sourcebookRequestId, sourcebookWrite, toSourcebookError } from "./sourcebookApi";
import "./sourcebook.css";

/**
 * WP-0373 MT-03 (VV-0373-POLICY-018, VV-0373-TD-014): the operator's pause of all Sourcebook fetching, inside
 * Options > Diagnostics > Sourcebook fetching. Live permission is separate. The pause state is read from `sourcebook.fetch.state` and
 * changed with `sourcebook.fetch.pause`. A seat cannot pause; the full bridge key can, and the line says so.
 * The switch can change outside this window (a full-key caller), and Options stays mounted while another page shows,
 * so the state is read again every FETCH_REFRESH_MS while the panel is on screen, and once more before a press.
 */
export type FetchState = {
  paused: boolean; actor: string | null; verified: boolean | null; updated_at_ms: number | null;
  live_supported?: boolean; live_enabled?: boolean; live_ready?: boolean;
};

export const FETCH_WORDS = {
  running: "Running",
  paused: "Paused",
  pause: "Pause fetching",
  resume: "Resume fetching",
  saving: "Saving…",
  explain: "Sourcebook reads pages and fetches pictures from sites for you and for agents. Pausing stops every Sourcebook request at once; a page that was read before still answers from VoxVulgi's copy.",
} as const;

/** How often the shown state is read again while the panel is on screen. */
export const FETCH_REFRESH_MS = 5000;

export const readFetchState = () => sourcebookInvoke<FetchState>("sourcebook.fetch.state", {}, { requestId: sourcebookRequestId("sourcebook.fetch.state", "options") });
export const setFetchPaused = (paused: boolean) => sourcebookWrite<{ paused: boolean }>("sourcebook.fetch.pause", { paused }, "options");
export const setFetchLive = (enabled: boolean) => sourcebookWrite<{ enabled: boolean }>("sourcebook.fetch.live", { enabled }, "options");

/** "by you" for the operator's window, else the name the full-key caller gave. */
export function pausedByText(state: Pick<FetchState, "actor">): string {
  const actor = (state.actor ?? "").trim();
  return !actor || actor === "operator" ? "by you" : `with the full key as ${actor}`;
}

/** "Running", "Paused", or "Paused by you since 15 Dec 2026, 09:42". */
export function fetchStateText(state: FetchState): string {
  if (!state.paused) {
    if (state.live_supported && !state.live_enabled) return "Live access off";
    if (state.live_supported && !state.live_ready) return "Live access unavailable";
    return FETCH_WORDS.running;
  }
  return state.updated_at_ms ? `${FETCH_WORDS.paused} ${pausedByText(state)} since ${dayTimeText(state.updated_at_ms)}` : FETCH_WORDS.paused;
}

function SeatDayRemoval() {
  const [seat, setSeat] = useState("");
  const [day, setDay] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function remove() {
    if (!seat || !day || busy) return;
    setBusy(true);
    setMessage("");
    try {
      const result = await sourcebookWrite<{ removed: number; still_from_source: number; skipped: number }>(
        "sourcebook.seat_day.reject", { seat, day: day.replace(/-/g, "") }, "options",
      );
      setMessage(`${result.removed} removed from books. ${result.still_from_source} kept through other sources. ${result.skipped} skipped.`);
    } catch (failure) {
      setMessage(toSourcebookError(failure).message);
    } finally {
      setBusy(false);
    }
  }
  return <details>
    <summary>Remove one day of agent additions</summary>
    <p>Remove the pictures this seat added to books on the selected UTC date. Files and other sources stay intact.</p>
    <div className="sb-pline sb-tight">
      <label>Seat name <input disabled={busy} value={seat} maxLength={31} onChange={event => { setSeat(event.target.value); setMessage(""); }} /></label>
      <label>UTC date <input disabled={busy} type="date" value={day} onChange={event => { setDay(event.target.value); setMessage(""); }} /></label>
      <button type="button" disabled={busy || !day || !/^[a-z][a-z0-9-]{1,30}$/.test(seat)} onClick={() => void remove()}>
        {busy ? "Removing…" : "Remove from books"}
      </button>
    </div>
    {message && <p role="status">{message}</p>}
  </details>;
}

export const FetchPausePanel = memo(function FetchPausePanel({ refreshMs = FETCH_REFRESH_MS }: { refreshMs?: number }) {
  const [state, setState] = useState<FetchState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const root = useRef<HTMLDivElement>(null);
  const busyRef = useRef(false);
  const generation = useRef(0);
  const everRead = useRef(false);

  useEffect(() => {
    let cancelled = false;
    const read = (version = generation.current) => readFetchState()
      .then((answer) => {
        if (cancelled || busyRef.current || version !== generation.current) return;
        if (!everRead.current) setError("");
        everRead.current = true;
        setState(answer);
      })
      // A later read that fails leaves what is shown; only a state never read says why.
      .catch((failure) => { if (!cancelled && !everRead.current) setError(toSourcebookError(failure).message); });
    void read();
    // A page that is not the current one is inside a `hidden` section (App.tsx): nothing is read for it.
    const timer = window.setInterval(() => { if (!busyRef.current && root.current && !root.current.closest("[hidden]")) void read(); }, refreshMs);
    return () => { cancelled = true; window.clearInterval(timer); };
  }, [refreshMs]);

  async function toggle(field: "paused" | "live_enabled") {
    if (!state || busyRef.current) return;
    ++generation.current;
    busyRef.current = true;
    setBusy(true);
    setError("");
    try {
      // The switch may have been turned elsewhere since the last read: then show that and change nothing,
      // so a pause somebody else set is not rewritten as the operator's.
      const now = await readFetchState();
      if (now[field] !== state[field] || typeof now[field] !== "boolean") {
        setState(now);
        return;
      }
      if (field === "paused") await setFetchPaused(!now.paused);
      else if (now.live_supported) await setFetchLive(!now.live_enabled);
      try {
        setState(await readFetchState());
      } catch (failure) {
        // The write succeeded. Don't leave a stale permission or pause state on screen.
        everRead.current = false;
        setState(null);
        throw failure;
      }
    } catch (failure) {
      setError(toSourcebookError(failure).message);
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  return <div className="sb-safety" data-testid="sb-fetch-pause-panel" ref={root}>
    <div className="kv"><div className="k">Status</div><div className="v sb-fetch-state" data-testid="sb-fetch-state">{state ? fetchStateText(state) : "-"}</div></div>
    <div className="sb-pline sb-tight">
      <button type="button" data-agent-action-id={SB_IDS.fetchPause} data-agent-effect-class="reversible_state_change" disabled={!state || busy} onClick={() => void toggle("paused")}>
        {busy ? FETCH_WORDS.saving : state?.paused ? FETCH_WORDS.resume : FETCH_WORDS.pause}
      </button>
      {error ? <span className="sb-say sb-say-stop" role="status">{state ? "Could not change it" : "Could not read it"}: {error}</span> : null}
    </div>
    {state?.live_supported && <div className="sb-pline sb-tight">
      {/* The public job can initialize a missing permission. Only the operator can change an existing choice. */}
      <button type="button" data-testid="sb-fetch-live" disabled={busy || typeof state.live_enabled !== "boolean"} onClick={() => void toggle("live_enabled")}>
        {state.live_enabled ? "Disable live access" : "Enable live access"}
      </button>
      <span>Live access is {state.live_enabled ? "on" : "off"}. It lets you and agents read public sites and stays set after restart. Pausing keeps this setting.</span>
    </div>}
    {state && <SearchKeys installed={state.live_supported === true} />}
    {state?.live_supported && <SeatDayRemoval />}
  </div>;
});
