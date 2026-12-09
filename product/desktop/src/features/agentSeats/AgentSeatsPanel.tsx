import { useCallback, useEffect, useRef, useState } from "react";
import { readIsolatedHeadless, type BridgeProbe } from "../sourcebook/adoptApi";
import {
  AGENT_SEATS_POLL_MS,
  SEAT_WORDS,
  doneSentence,
  fillWords,
  makeSeat,
  newSeatKey,
  plainSeatPath,
  readSeatsStatus,
  seatDayText,
  seatTimeText,
  setSeatEnabled,
  toSeatFailure,
  type SeatChange,
  type SeatFailure,
  type SeatRow,
  type SeatsStatus,
} from "./agentSeatsApi";
import "./agentSeats.css";

/**
 * WP-0366 AgentSeatsPanel (VV-0366-POLICY-005, 019; VV-0366-TD-021; contract decisions options, mockup, ui-ids):
 * the last section of Options > Diagnostics. One list with the buttons on each row, the make row and one status line;
 * no card, no bordered box, no style attribute. A control whose action would be refused is off, with its note. The panel
 * never receives or shows a seat key or its hash; the window commands answer the seat file's path only.
 */
type Shown = { kind: "done"; text: string } | { kind: "refused"; failure: SeatFailure };

/** Agent action attributes on an isolated --agent-headless profile only; the installed app's controls carry none (decision ui-ids). */
function agentAction(isolated: boolean, id: string, effect: "read_only" | "reversible_state_change", input = false): Record<string, string> {
  if (!isolated) return {};
  return input
    ? { "data-agent-action-id": id, "data-agent-effect-class": effect, "data-agent-input-kind": "text" }
    : { "data-agent-action-id": id, "data-agent-effect-class": effect };
}

function useIsolatedHeadless(probe: BridgeProbe | undefined): boolean {
  const [value, setValue] = useState(false);
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let tries = 0;
    const ask = async () => {
      const answer = await readIsolatedHeadless(probe);
      if (!live) return;
      if (answer === null) {
        tries += 1;
        if (tries < 15) timer = setTimeout(() => void ask(), 2_000);
        return;
      }
      setValue(answer);
    };
    void ask();
    return () => { live = false; if (timer) clearTimeout(timer); };
  }, [probe]);
  return value;
}

export function AgentSeatsPanel({ probe }: { probe?: BridgeProbe } = {}) {
  const isolated = useIsolatedHeadless(probe);
  const [status, setStatus] = useState<SeatsStatus | null>(null);
  const [loadFailure, setLoadFailure] = useState<SeatFailure | null>(null);
  const [shown, setShown] = useState<Shown | null>(null);
  const [name, setName] = useState("");
  const [confirmFor, setConfirmFor] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const live = useRef(true);
  const reading = useRef(false);
  const changing = useRef(false);
  const nameTouched = useRef(false);

  const take = useCallback((next: SeatsStatus) => {
    setStatus(next);
    if (!nameTouched.current) setName(next.next_name ?? "");
  }, []);

  const refresh = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    try {
      const next = await readSeatsStatus();
      if (!live.current) return;
      take(next);
      setLoadFailure(null);
    } catch (error) {
      if (live.current) setLoadFailure(toSeatFailure(error));
    } finally {
      reading.current = false;
    }
  }, [take]);

  useEffect(() => {
    live.current = true;
    void refresh();
    const timer = setInterval(() => void refresh(), AGENT_SEATS_POLL_MS);
    return () => { live.current = false; clearInterval(timer); };
  }, [refresh]);

  const change = useCallback(async (run: () => Promise<SeatChange>) => {
    if (changing.current) return;
    changing.current = true;
    setBusy(true);
    try {
      const result = await run();
      if (!live.current) return;
      if (result.done.action === "made") nameTouched.current = false;
      take(result.status);
      setShown({ kind: "done", text: doneSentence(result.done) });
    } catch (error) {
      if (live.current) setShown({ kind: "refused", failure: toSeatFailure(error) });
    } finally {
      changing.current = false;
      if (live.current) {
        setBusy(false);
        setConfirmFor(null);
      }
    }
    if (live.current) void refresh();
  }, [refresh, take]);

  const seats = status?.seats ?? [];
  const unreadable = status?.record_state === "unreadable";
  const safeMode = status?.safe_mode === true;
  // Every change is refused in Safe Mode and while the list is unreadable; nothing is changed before the list was read.
  const changesOff = !status || safeMode || unreadable;
  const atMostSeats = !!status && seats.length >= status.max_seats;
  const enabledCount = seats.filter((row) => row.enabled).length;
  const atMostEnabled = !!status && enabledCount >= status.max_enabled;
  const makeOff = changesOff || atMostSeats;
  const showLimitNotes = !!status && !safeMode && !unreadable;
  const line = loadFailure ? { kind: "refused" as const, failure: loadFailure } : shown;

  const openManual = () => window.dispatchEvent(new Event("voxvulgi-open-manual"));

  const row = (seat: SeatRow) => {
    const toggleOff = changesOff || busy || (!seat.enabled && atMostEnabled);
    return (
      <li key={seat.seat} className="as-row" data-testid={`agent-seats-row.${seat.seat}`}>
        <span className="as-name">{seat.seat}</span>
        <span className={seat.enabled ? "as-state" : "as-state as-off"}>{seat.enabled ? SEAT_WORDS.row_enabled : SEAT_WORDS.row_disabled}</span>
        <span className="as-fact">{fillWords(SEAT_WORDS.row_made, { date: seatDayText(seat.created_at_ms) })}</span>
        <span className="as-fact">{seat.last_call_at_ms == null ? SEAT_WORDS.row_no_call : fillWords(SEAT_WORDS.row_last_call, { time: seatTimeText(seat.last_call_at_ms) })}</span>
        <span className="as-fact">{fillWords(SEAT_WORDS.row_calls_minute, { n: seat.calls_last_minute })}</span>
        <span className="as-buttons">
          <button type="button" data-testid={`agent-seats-toggle.${seat.seat}`} {...agentAction(isolated, `agent-seats-toggle.${seat.seat}`, "reversible_state_change")} disabled={toggleOff}
            onClick={() => void change(() => setSeatEnabled(seat.seat, !seat.enabled))}>{seat.enabled ? SEAT_WORDS.disable_button : SEAT_WORDS.enable_button}</button>
          <button type="button" data-testid={`agent-seats-new-key.${seat.seat}`} {...agentAction(isolated, `agent-seats-new-key.${seat.seat}`, "reversible_state_change")} disabled={changesOff || busy}
            aria-expanded={confirmFor === seat.seat} onClick={() => setConfirmFor(seat.seat)}>{SEAT_WORDS.new_key_button}</button>
        </span>
        <span className="as-path">{fillWords(SEAT_WORDS.row_file, { seat_file: plainSeatPath(seat.seat_file) })}</span>
        {confirmFor === seat.seat ? (
          <span className="as-confirm" role="group" aria-label={SEAT_WORDS.new_key_button}>
            <span>{SEAT_WORDS.new_key_confirm}</span>
            <button type="button" data-testid="agent-seats-new-key-confirm" {...agentAction(isolated, "agent-seats-new-key-confirm", "reversible_state_change")} disabled={changesOff || busy}
              onClick={() => void change(() => newSeatKey(seat.seat))}>{SEAT_WORDS.new_key_confirm_yes}</button>
            <button type="button" data-testid="agent-seats-new-key-cancel" {...agentAction(isolated, "agent-seats-new-key-cancel", "read_only")}
              onClick={() => setConfirmFor(null)}>{SEAT_WORDS.new_key_confirm_no}</button>
          </span>
        ) : null}
      </li>
    );
  };

  return (
    <section className="options-setting-section as-section" aria-labelledby="agent-seats-heading" data-testid="agent-seats-section">
      <h2 id="agent-seats-heading">{SEAT_WORDS.heading}</h2>
      <p>{SEAT_WORDS.intro}</p>
      <p>{SEAT_WORDS.limits_line}</p>
      <p className="as-help">
        <button type="button" data-testid="agent-seats-help" {...agentAction(isolated, "agent-seats-help", "read_only")} aria-label={SEAT_WORDS.help_button_label} onClick={openManual}>?</button>
        <span>{SEAT_WORDS.help_line}</span>
      </p>
      {status && seats.length === 0 && !unreadable ? <p className="as-empty">{SEAT_WORDS.empty}</p> : null}
      {seats.length > 0 || unreadable ? <ul className="as-list" data-testid="agent-seats-list">{seats.map(row)}</ul> : null}
      {showLimitNotes && atMostEnabled && seats.some((seat) => !seat.enabled) ? <p className="as-note">{SEAT_WORDS.note_three_enabled}</p> : null}
      <div className="as-make">
        <label htmlFor="agent-seats-name">{SEAT_WORDS.name_label}</label>
        <input id="agent-seats-name" type="text" data-testid="agent-seats-name" {...agentAction(isolated, "agent-seats-name", "read_only", true)} value={name} spellCheck={false} autoComplete="off"
          disabled={makeOff} onChange={(event) => { nameTouched.current = true; setName(event.currentTarget.value); }} />
        <button type="button" data-testid="agent-seats-make" {...agentAction(isolated, "agent-seats-make", "reversible_state_change")} disabled={makeOff || busy}
          onClick={() => { const seat = name.trim(); void change(() => makeSeat(seat)); }}>{SEAT_WORDS.make_button}</button>
      </div>
      {line ? (
        line.kind === "done"
          ? <p className="as-say as-ok" role="status" data-testid="agent-seats-status">{line.text}</p>
          : <p className="as-say as-stop" role="alert" data-testid="agent-seats-status" {...(line.failure.code ? { "data-error-code": line.failure.code } : {})}>
              <span className="as-prefix">{SEAT_WORDS.refused_prefix}</span>{line.failure.message}
            </p>
      ) : null}
      {showLimitNotes && atMostSeats ? <p className="as-note">{SEAT_WORDS.note_four_seats}</p> : null}
      {safeMode ? <p className="as-note">{SEAT_WORDS.note_safe_mode}</p> : null}
      {unreadable ? <p className="as-note">{SEAT_WORDS.note_unreadable}</p> : null}
    </section>
  );
}
