import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { readCalendarGrid, type CalendarGrid, type StripAnswer, type StripMonth } from "./calendarApi";
import { toSourcebookError } from "./sourcebookApi";

/**
 * WP-0362 year strip (VV-0362-POLICY-008, TD-015; decision year-strip; s0-gaps 14): one line per year that holds a shown
 * event, newest first, three open at a time ("More years" pages three further back, "Newer years" back again), a dot per
 * month sized by its pictures in one neutral colour, "*" on a month with an event today or later.
 * Clicking a month moves the list there. "One line" folds the strip to its one-line year summary.
 */
export const STRIP_YEARS_OPEN = 3;
const MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const SIZE_WORDS = ["no pictures", "1 to 9 pictures", "10 to 99 pictures", "100 or more pictures"];

export const stripMonthId = (year: number, month: number) => idFor(SB_IDS.calStrip, `${year}-${String(month).padStart(2, "0")}`);
export function monthLabel(year: number, month: number, entry: StripMonth | undefined): string {
  const name = `${MONTH_NAMES[month - 1]} ${year}`;
  if (!entry || entry.events <= 0) return `${name}, no event`;
  return `${name}, ${SIZE_WORDS[Math.max(0, Math.min(3, entry.size))]}${entry.upcoming ? ", coming up" : ""}`;
}
/** "Years: 2026 · 2025 · 2024 · 3 more". */
export function yearsSummary(answer: StripAnswer | null): string {
  const years = answer?.years ?? [];
  if (!years.length) return answer ? "Years: none yet" : "Years: …";
  const shown = years.slice(0, STRIP_YEARS_OPEN).map((entry) => String(entry.year));
  const more = years.length - shown.length;
  return `Years: ${shown.join(" · ")}${more > 0 || answer?.more_years ? ` · ${more > 0 ? `${groupDigits(more)} more` : "more"}` : ""}`;
}

export function YearStrip({ answer, oneLine, offset, current, onPick, onOneLine, onShow, onOffset, error = null }: {
  answer: StripAnswer | null;
  oneLine: boolean;
  /** The first year shown (an index into answer.years). */
  offset: number;
  /** The month the list was moved to ("YYYY-MM"), outlined. */
  current: string | null;
  onPick: (year: number, month: number) => void;
  onOneLine: () => void;
  onShow: () => void;
  onOffset: (offset: number) => void;
  error?: string | null;
}) {
  const [expanded, setExpanded] = useState<number>();
  const [restore, setRestore] = useState<number>();
  const opener = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (!expanded && restore) opener.current?.focus();
  }, [expanded, restore]);
  if (expanded && answer && !oneLine) {
    return <YearGrid year={expanded} current={current} answer={answer} onPick={onPick}
      onClose={() => { setRestore(expanded); setExpanded(undefined); }} />;
  }
  if (oneLine) {
    return <div className="sb-ystrip sb-ystrip-one" role="group" aria-label="Year strip" data-testid="sb-cal-strip">
      <div className="sb-ycompact"><span>{error ? `Could not read the years: ${error}` : yearsSummary(answer)}</span>
        <button type="button" className="sb-btn-small" aria-label="Show the year strip" data-agent-action-id={SB_IDS.calStripShow} data-agent-effect-class="read_only" onClick={onShow}>Show strip</button>
      </div>
    </div>;
  }
  const years = answer?.years ?? [];
  const page = years.slice(offset, offset + STRIP_YEARS_OPEN);
  const more = offset + STRIP_YEARS_OPEN < years.length;
  return <div className="sb-ystrip" role="group" aria-label="Year strip: dot size is pictures" data-testid="sb-cal-strip">
    <div className="sb-yrow sb-yhead" aria-hidden="true"><span />{MONTH_NAMES.map((name) => <span key={name} className="sb-ym">{name}</span>)}<span /></div>
    {error ? <p className="sb-notice" role="alert">Could not read the years: {error}</p> : null}
    {!error && answer && !years.length ? <div className="sb-yrow"><span className="sb-yy" /><span className="sb-yempty">No events yet.</span>
      <span className="sb-yright"><button type="button" className="sb-btn-small" aria-label="Show the strip as one line" data-agent-action-id={SB_IDS.calStripOneLine} data-agent-effect-class="read_only" onClick={onOneLine}><span>One line</span></button></span></div> : null}
    {page.map((entry, index) => {
      const byMonth = new Map(entry.months.map((month) => [month.month, month]));
      return <div key={entry.year} className="sb-yrow">
        <button type="button" className="sb-yy" ref={restore === entry.year ? opener : undefined}
          aria-label={`Choose a month in ${entry.year}`} title="Show months"
          data-agent-action-id={`sb-cal-year-${entry.year}`} data-agent-effect-class="read_only"
          onClick={() => setExpanded(entry.year)}>{entry.year}</button>
        {MONTH_NAMES.map((_, at) => {
          const month = at + 1;
          const value = byMonth.get(month);
          const key = `${entry.year}-${String(month).padStart(2, "0")}`;
          return <button key={month} type="button" className={`sb-mcell${current === key ? " sb-mcell-cur" : ""}`} aria-label={monthLabel(entry.year, month, value)}
            data-agent-action-id={stripMonthId(entry.year, month)} data-agent-effect-class="read_only" onClick={() => onPick(entry.year, month)}>
            {value && value.events > 0 ? <span className={`sb-sd sb-sd${Math.max(0, Math.min(3, value.size))}`} /> : null}
            {value?.upcoming ? <span className="sb-up" aria-hidden="true">*</span> : null}
          </button>;
        })}
        <span className="sb-yright">
          {index === 0 && offset > 0 ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calNewerYears} data-agent-effect-class="read_only" onClick={() => onOffset(Math.max(0, offset - STRIP_YEARS_OPEN))}>Newer years</button> : null}
          {index === 0 && offset === 0 ? <button type="button" className="sb-btn-small" aria-label="Show the strip as one line" data-agent-action-id={SB_IDS.calStripOneLine} data-agent-effect-class="read_only" onClick={onOneLine}><span>One line</span></button> : null}
          {index === page.length - 1 && more ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calMoreYears} data-agent-effect-class="read_only" onClick={() => onOffset(offset + STRIP_YEARS_OPEN)}>More years</button> : null}
        </span>
      </div>;
    })}
  </div>;
}

function YearGrid({ year, answer, current, onPick, onClose }: {
  year: number; answer: StripAnswer; current: string | null;
  onPick: (year: number, month: number) => void; onClose: () => void;
}) {
  const [grid, setGrid] = useState<CalendarGrid>();
  const [error, setError] = useState("");
  const focus = useRef<HTMLButtonElement>(null);
  const moveFocus = useRef(true);
  const request = useRef(0);
  const selected = current ? current + "-01" : undefined;
  const initial = selected && Number(selected.slice(0, 4)) === year ? selected : `${year}-01-01`;

  function load(day: string, key?: string, shift?: boolean) {
    const id = ++request.current;
    setError("");
    readCalendarGrid(day, selected, key, shift).then(reply => {
      if (id === request.current) setGrid(reply);
    }).catch(reason => {
      if (id === request.current) setError(toSourcebookError(reason).message);
    });
  }
  useEffect(() => {
    load(initial);
    return () => { request.current++; };
  }, [initial, selected]);
  useLayoutEffect(() => {
    if (grid && moveFocus.current && (document.activeElement === document.body || focus.current?.closest('[role="grid"]')?.contains(document.activeElement))) {
      focus.current?.focus();
    }
  }, [grid]);

  function page(key: "PageUp" | "PageDown") {
    if (!grid) return;
    moveFocus.current = false;
    load(grid.focus, key);
  }
  const shown = grid ? Number(grid.focus.slice(0, 4)) : year;
  const months = answer.years.find(entry => entry.year === shown)?.months;
  return <div className="sb-ystrip sb-year-grid" data-testid="sb-cal-strip"
    onKeyDown={event => { if (event.key === "Escape") { event.preventDefault(); onClose(); } }}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) moveFocus.current = false; }}>
    <div className="sb-year-controls">
      <strong aria-live="polite">{shown}</strong>
      <button type="button" data-agent-action-id="sb-cal-year-prev" data-agent-effect-class="read_only" disabled={!grid || shown <= 1900}
        onClick={() => page("PageUp")}>Previous year</button>
      <button type="button" data-agent-action-id="sb-cal-year-next" data-agent-effect-class="read_only" disabled={!grid || shown >= 2100}
        onClick={() => page("PageDown")}>Next year</button>
      <button type="button" data-agent-action-id="sb-cal-year-close" data-agent-effect-class="read_only" onClick={onClose}>Back to years</button>
    </div>
    {grid && <div role="grid" aria-label={`Months of ${shown}`}>
      {grid.cells.map((_, i) => i % 3 === 0 && <div role="row" key={i}>
        {grid.cells.slice(i, i + 3).map(({ day, tab_stop, selected }, index) => {
          if (!day) return null;
          const month = Number(day.slice(5, 7));
          const value = months?.find(entry => entry.month === month);
          const label = !months ? `${MONTH_NAMES[month - 1]} ${shown}` : monthLabel(shown, month, value);
          return <div role="gridcell" key={index} aria-selected={selected}>
            <button type="button" ref={tab_stop ? focus : undefined} tabIndex={tab_stop ? 0 : -1}
              aria-label={label} data-agent-action-id={stripMonthId(shown, month)} data-agent-effect-class="read_only"
              onClick={() => { onPick(shown, month); onClose(); }}
              onKeyDown={event => {
                if (event.altKey || event.ctrlKey || event.metaKey || !["Home", "End", "PageUp", "PageDown", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
                event.preventDefault();
                moveFocus.current = true;
                load(day, event.key, event.shiftKey);
              }}>
              {MONTH_NAMES[month - 1]}{value?.events ? ` · ${value.events}` : ""}
            </button>
          </div>;
        })}
      </div>)}
    </div>}
    {error ? <span role="alert">Could not load months. {error}</span> : !grid && <span role="status">Reading months…</span>}
  </div>;
}
