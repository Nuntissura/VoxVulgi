import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { dayFromText, isoDay, kindWord, readCalendarGrid, readCalendarRange, type CalendarRange, type RangeView } from "./calendarApi";
import { toSourcebookError } from "./sourcebookApi";
import { labelOf, type SubjectCatalogState } from "./subjectCatalog";
import { CalendarCells, focusGridControl, MONTH_NAMES } from "./YearStrip";

const eventsText = (count: number) => `${count} event${count === 1 ? "" : "s"}`;

export type RangePosition = { focus: string; selected?: string; pages: string[]; scroll?: number };

export function CalendarRangeView({ view, who, catalog, today, position, change, reload }: {
  view: RangeView; who: string; catalog: SubjectCatalogState; today: string; position: RangePosition;
  change: (next: RangePosition, view: RangeView, eventId?: string) => void; reload: number;
}) {
  const { focus, selected, pages } = position;
  const month = view === "month";
  const period = focus.slice(0, month ? 7 : 4);
  const title = month ? MONTH_NAMES[Number(focus.slice(5, 7)) - 1] + " " + focus.slice(0, 4) : period;
  const cursor = pages[pages.length - 1];
  const [jump, setJump] = useState(0);
  const query = JSON.stringify([view, who, period, selected, cursor, reload, jump]);
  const [result, setResult] = useState<{ query: string; grid: CalendarRange }>();
  const grid = result?.query === query ? result.grid : null;
  const [error, setError] = useState("");
  const [date, setDate] = useState(focus);
  const control = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const step = useRef(0);
  const moveFocus = useRef(false);

  useEffect(() => {
    let active = true;
    setError("");
    readCalendarRange(view, focus, who, selected, cursor).then(grid => {
      if (active) setResult({ query, grid });
    }).catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; step.current++; };
  }, [query, who]);

  useLayoutEffect(() => {
    if (!grid) return;
    focusGridControl(moveFocus.current, control.current);
    moveFocus.current = false;
  }, [grid]);
  useLayoutEffect(() => {
    if (grid && list.current) list.current.scrollTop = position.scroll ?? 0;
  }, [grid?.rows]);

  function go(day: string, next: RangeView = view, select = false) {
    step.current++;
    setError("");
    setDate(day);
    setJump(n => n + 1);
    change({ focus: day, selected: select ? day : undefined, pages: [] }, next);
  }

  async function move(day: string, key: string, shift = false, keyboard = true) {
    const id = ++step.current;
    try {
      const moved = await readCalendarGrid(day, selected, key, shift, view);
      if (id !== step.current) return;
      moveFocus.current = keyboard;
      if (grid && moved.focus.startsWith(period)) {
        const cells = moved.cells.map((cell, i) => ({ ...cell, count: grid.cells[i].count }));
        setResult({ query, grid: { ...grid, cells, focus: moved.focus } });
        setDate(moved.focus);
        change({ ...position, focus: moved.focus }, view);
      } else go(moved.focus);
    } catch (reason) {
      if (id === step.current) setError(toSourcebookError(reason).message);
    }
  }

  return <section className="sb-range" aria-label="Calendar dates">
    <form className="sb-range-nav" onSubmit={event => {
      event.preventDefault();
      const parsed = dayFromText(date);
      if (parsed && parsed >= 19000101 && parsed <= 21001231) go(isoDay(parsed));
      else setError("Enter a real date from 1900 to 2100 in YYYY-MM-DD format.");
    }}>
      <button type="button" aria-label={`Previous ${view}`} data-agent-action-id="sb-cal-prev" data-agent-effect-class="read_only"
        disabled={period === (month ? "1900-01" : "1900")} onClick={() => void move(focus, "PageUp", false, false)}>‹</button>
      <strong aria-live="polite">{title}</strong>
      <button type="button" aria-label={`Next ${view}`} data-agent-action-id="sb-cal-next" data-agent-effect-class="read_only"
        disabled={period === (month ? "2100-12" : "2100")} onClick={() => void move(focus, "PageDown", false, false)}>›</button>
      <button type="button" data-agent-action-id="sb-cal-today" data-agent-effect-class="read_only" onClick={() => go(today, "month", true)}>Today</button>
      <input type="text" aria-label="Jump to date (YYYY-MM-DD)" value={date} data-agent-action-id="sb-cal-date" data-agent-input-kind="text"
        data-agent-effect-class="read_only" onChange={event => setDate(event.currentTarget.value)} />
      <button type="submit" data-agent-action-id="sb-cal-go" data-agent-effect-class="read_only">Go</button>
      {grid && <span>{eventsText(grid.period_total)} this {view}{grid.partial_count > 0 && ` · ${grid.partial_count} partial date${grid.partial_count === 1 ? "" : "s"}`}</span>}
    </form>
    {error && <span role="alert">{error}</span>}
    {!grid && !error && <span role="status">Reading calendar…</span>}
    {grid && <div className="sb-range-content">
      <div className={month ? "sb-rmonth" : "sb-ryear"}>
        <CalendarCells grid={grid} label={title} focus={control} columns={month ? 7 : 3}
          onMove={move} onPick={day => { moveFocus.current = true; go(day, "month", month); }}
          describe={(day, i) => {
            const count = grid.cells[i].count;
            const key = day.slice(0, month ? 10 : 7);
            const name = month ? String(Number(day.slice(8))) : MONTH_NAMES[Number(day.slice(5, 7)) - 1];
            return { id: `sb-cal-${month ? "day" : "month"}-${key}`, label: `${key}, ${eventsText(count)}`, text: count ? `${name} · ${count}` : name };
          }} />
      </div>
      <div className="sb-range-results">
        <div className="sb-range-nav">
          <strong>{selected || title} · {grid.total}</strong>
          {selected && <button type="button" data-agent-action-id="sb-cal-whole" data-agent-effect-class="read_only"
            onClick={() => go(focus)}>Whole month</button>}
          {pages.length > 0 && <button type="button" data-agent-action-id="sb-cal-range-prev" data-agent-effect-class="read_only"
            onClick={() => change({ focus, selected, pages: pages.slice(0, -1) }, view)}>Previous</button>}
          {grid.next_cursor && <button type="button" data-agent-action-id="sb-cal-range-next" data-agent-effect-class="read_only"
            onClick={() => change({ focus, selected, pages: [...pages, grid.next_cursor!] }, view)}>Next</button>}
        </div>
        <div ref={list} role="region" aria-label="Events in range" data-agent-scroll-region="true" className="sb-range-list">
          {!grid.rows.length && <p>No events for this selection.</p>}
          {grid.rows.map(row => <div className="sb-range-event" key={row.event_id}>
            <button type="button" data-agent-action-id={`sb-cal-range-event-${row.event_id}`} data-agent-effect-class="read_only"
              onClick={() => change({ ...position, scroll: list.current?.scrollTop }, view, row.event_id)} dir="auto">{row.name}</button>
            <div>{[row.day_text, row.time_text || row.zone, kindWord(row.kind), row.timeline_state, row.media_count === 0 && "No media"].filter(Boolean).join(" · ")}</div>
            <div>{row.subject_ids.length ? row.subject_ids.map(id => labelOf(catalog, id)).join(" · ") : "Unassigned"}</div>
            {row.group_only && <div>Group only · individual attendance unknown</div>}
            {row.published_on && <div>Published {row.published_on}</div>}
          </div>)}
        </div>
      </div>
    </div>}
  </section>;
}
