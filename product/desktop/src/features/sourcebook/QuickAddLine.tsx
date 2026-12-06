import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { SB_IDS, idFor } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import {
  ADD_HINT,
  MAX_LINE_CHARS,
  PARSE_DELAY_MS,
  calendarClock,
  defineEvent,
  dayText,
  kindWord,
  parseLine,
  placeText,
  todayOf,
  whenChipText,
  type CalendarClock,
  type EventDefineAnswer,
  type EventDefineInput,
  type ParseAnswer,
  type ParseToken,
  type TokenRole,
} from "./calendarApi";

/**
 * WP-0362 add line (VV-0362-POLICY-010 to 013, TD-012; decision quick-add; mock-up states add, add-refusal, saved): one line of at
 * most 200 characters; 150 ms after typing stops sourcebook.calendar.parse reads it (nothing is saved by typing); the words it
 * understood are highlighted in the line and shown as the chips Who, What, When and Where under it, each with "×", which sends
 * its spans back as dropped_spans so they become part of the name again. Save (or Enter) saves exactly the fields the chips
 * show through sourcebook.calendar.event.define. A refusal is one sentence under the line and Save stays disabled.
 */
type Chip = { key: string; label: string; value: string; spans: Array<[number, number]> };
const CHIP_ROLES: Record<string, TokenRole[]> = { who: ["who"], what: ["kind"], when: ["date", "time", "zone"], where: ["venue", "city"] };

/** The chips of an answer, in the line's order Who, What, When, Where; a chip without tokens has no "×" spans. */
export function chipsOf(answer: ParseAnswer, clock: CalendarClock = calendarClock()): Chip[] {
  const spans = (roles: TokenRole[]) => answer.tokens.filter((token) => roles.includes(token.role)).map((token): [number, number] => [token.start, token.end]);
  const chips: Chip[] = [];
  if (answer.who.length) chips.push({ key: "who", label: "Who", value: answer.who.map((who) => who.name).join(", "), spans: spans(CHIP_ROLES.who) });
  if (answer.what.name || answer.what.kind) {
    const kind = kindWord(answer.what.kind || "other");
    const value = answer.what.name && kind !== answer.what.name.toLowerCase() ? `${answer.what.name} (${kind})` : answer.what.name || kind;
    chips.push({ key: "what", label: "What", value, spans: spans(CHIP_ROLES.what) });
  }
  if (answer.when) chips.push({ key: "when", label: "When", value: whenChipText(answer.when, clock), spans: spans(CHIP_ROLES.when) });
  const where = placeText(answer.where.venue, answer.where.city);
  if (where) chips.push({ key: "where", label: "Where", value: where, spans: spans(CHIP_ROLES.where) });
  return chips;
}

/** The event.define input of exactly what the chips show (decision quick-add: "saved with exactly the fields the preview showed"). */
export function defineInputOf(answer: ParseAnswer, clock: CalendarClock = calendarClock()): EventDefineInput | null {
  if (!answer.can_save || !answer.when) return null;
  const when = answer.when;
  const at = typeof when.start_ms === "number" ? when.start_ms : Date.UTC(Math.floor(when.bounds.earliest / 10_000), Math.floor(when.bounds.earliest / 100) % 100 - 1, when.bounds.earliest % 100, 12);
  return {
    event_id: null,
    name: answer.what.name,
    other_names: [],
    kind: answer.what.kind || "other",
    when: { start: when.start, end: when.end },
    local_offset_min: clock.offsetAt(at),
    zone: when.zone,
    venue: answer.where.venue,
    city: answer.where.city,
    subject_ids: answer.who.map((who) => who.subject_id),
  };
}

/** "summer fansite meetup · Mon 14 Dec 2026 · Seoul" for the Saved line. */
export function savedSummary(input: EventDefineInput, answer: ParseAnswer): string {
  const day = answer.when ? dayText(answer.when.bounds.earliest) : "";
  return [input.name, day, placeText(input.venue, input.city)].filter(Boolean).join(" · ");
}

/** The line split at the token spans (code point offsets) for the highlight under the text. */
function segments(text: string, tokens: readonly ParseToken[]): Array<{ text: string; role: TokenRole | null }> {
  const chars = Array.from(text);
  const out: Array<{ text: string; role: TokenRole | null }> = [];
  let at = 0;
  for (const token of [...tokens].filter((t) => t.role !== "name").sort((a, b) => a.start - b.start)) {
    if (token.start < at || token.end > chars.length || token.end <= token.start) continue;
    if (token.start > at) out.push({ text: chars.slice(at, token.start).join(""), role: null });
    out.push({ text: chars.slice(token.start, token.end).join(""), role: token.role });
    at = token.end;
  }
  if (at < chars.length) out.push({ text: chars.slice(at).join(""), role: null });
  return out;
}

export function QuickAddLine({ subjectId, status, onSaved, disabled = false, clock = calendarClock(), delayMs = PARSE_DELAY_MS, foldHint = false }: {
  subjectId: string | null;
  /** The calendar's status line (Saved · Undo, a refusal of another action), shown while nothing is typed. */
  status: ReactNode;
  onSaved: (answer: EventDefineAnswer, input: EventDefineInput, summary: string) => void;
  disabled?: boolean;
  clock?: CalendarClock;
  delayMs?: number;
  /** D10: leave out the chips line while it would only show the typing hint (the import check or its report is open). */
  foldHint?: boolean;
}) {
  const [text, setText] = useState("");
  const [dropped, setDropped] = useState<Array<[number, number]>>([]);
  const [parsed, setParsed] = useState<{ key: string; answer: ParseAnswer | null; error: string | null } | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const backRef = useRef<HTMLDivElement>(null);
  const key = `${text}\n${JSON.stringify(dropped)}\n${subjectId ?? ""}`;
  const keyRef = useRef(key);
  keyRef.current = key;

  useEffect(() => {
    if (!text.trim()) { setParsed(null); return; }
    const line = text;
    const spans = dropped;
    const at = key;
    const timer = setTimeout(() => {
      const now = clock.now();
      parseLine({ line, today: todayOf(clock), local_zone: clock.zone(), local_offset_min: clock.offsetAt(now), subject_id: subjectId, dropped_spans: spans })
        .then((answer) => { if (keyRef.current === at) setParsed({ key: at, answer, error: null }); })
        .catch((error) => { if (keyRef.current === at) setParsed({ key: at, answer: null, error: toSourcebookError(error).message }); });
    }, delayMs);
    return () => clearTimeout(timer);
  }, [key]);

  const answer = parsed?.key === key ? parsed.answer : null;
  const chips = useMemo(() => (answer ? chipsOf(answer, clock) : []), [answer, clock]);
  const input = answer ? defineInputOf(answer, clock) : null;
  const canSave = !disabled && !saving && input !== null && Array.from(text).length <= MAX_LINE_CHARS;

  async function save() {
    if (!canSave || !answer || !input) return;
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await defineEvent(input);
      onSaved(saved, input, savedSummary(input, answer));
      setText("");
      setDropped([]);
      setParsed(null);
    } catch (error) {
      setSaveError(toSourcebookError(error).message);
    } finally {
      setSaving(false);
    }
  }

  const drop = (chip: Chip) => {
    if (!chip.spans.length) return;
    setDropped((current) => [...current, ...chip.spans.filter(([a, b]) => !current.some(([c, d]) => c === a && d === b))]);
  };

  const problem = parsed?.key === key ? (parsed.error ? `Could not read the line: ${parsed.error}` : answer?.problems[0] ?? null) : null;
  let line: ReactNode;
  if (saveError) line = <span className="sb-qrefuse" role="alert" data-testid="sb-cal-add-error">{saveError}</span>;
  else if (text.trim() && problem) line = <span className="sb-qrefuse" role="alert" data-testid="sb-cal-add-refusal">{problem}</span>;
  else if (text.trim() && chips.length) {
    let n = 0;
    line = <>{chips.map((chip) => {
      const id = chip.spans.length ? idFor(SB_IDS.calChipDrop, String((n += 1))) : null;
      return <span key={chip.key} className="sb-qchipgroup"><span className="sb-qk">{chip.label}</span>
        <span className="sb-qchip" data-testid={`sb-cal-chip-${chip.key}`}><span className="sb-qv">{chip.value}</span>
          {id ? <button type="button" className="sb-qx" aria-label={`Not ${chip.label.toLowerCase()}: make it part of the name`} data-agent-action-id={id} data-agent-effect-class="read_only" onClick={() => drop(chip)}>×</button> : null}
        </span></span>;
    })}</>;
  } else if (text.trim()) line = <span className="sb-qhint">Reading…</span>;
  else line = status ?? <span className="sb-qhint">{ADD_HINT}</span>;
  const hintOnly = !saveError && !text.trim() && !status;

  return <>
    <div className="sb-addline">
      <label className="sb-addlabel" htmlFor="sb-cal-add-input">Add:</label>
      <div className="sb-qa">
        <div className="sb-qa-back" ref={backRef} aria-hidden="true">{answer ? segments(text, answer.tokens).map((part, index) => <span key={index} className={part.role ? `sb-tk sb-tk-${part.role}` : undefined}>{part.text}</span>) : text}</div>
        <input
          id="sb-cal-add-input"
          type="text"
          className="sb-qa-input"
          value={text}
          spellCheck={false}
          placeholder="summer fansign 14 dec 19:00 @ Yes24 Live Hall"
          aria-label="Add an event"
          disabled={disabled}
          data-agent-action-id={SB_IDS.calAddLine}
          data-agent-effect-class="read_only"
          data-agent-input-kind="text"
          onChange={(event) => { setText(event.currentTarget.value); setDropped([]); setSaveError(null); }}
          onScroll={(event) => { if (backRef.current) backRef.current.scrollLeft = event.currentTarget.scrollLeft; }}
          onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void save(); } }}
        />
      </div>
      <button type="button" className="btn-primary" disabled={!canSave} data-agent-action-id={SB_IDS.calAddSave} data-agent-effect-class="reversible_state_change" onClick={() => void save()}>{saving ? "Saving…" : "Save"}</button>
    </div>
    {foldHint && hintOnly ? null : <div className="sb-chipsline" role="status" data-testid="sb-cal-chips">{line}</div>}
  </>;
}
