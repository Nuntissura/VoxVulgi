import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import type { StripAnswer, StripMonth } from "./calendarApi";
import { monthDepthWords, type StripMonthDepth } from "./coloursApi";

/**
 * WP-0362 year strip (VV-0362-POLICY-008, TD-015; decision year-strip; s0-gaps 14): one line per year that holds a shown
 * event, newest first, three open at a time ("More years" pages three further back, "Newer years" back again), a dot per
 * month sized by its pictures in one neutral colour (colour is packet 7's), "*" on a month with an event today or later.
 * Clicking a month moves the list there. "One line" folds the strip to its one-line year summary.
 * WP-0363 (VV-0363-POLICY-010; decision strip; interface.glyphs.strip): a coloured month's dot gains sb-dd, its depth class and
 * sb-dd-oor when a known source is out of reach, and its name gains the words; a month without a colour keeps today's markup and
 * name (CSS draws it as a small square). Colours come from classes only: the strip holds no style attribute.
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
      <span className="sb-yright"><button type="button" className="sb-btn-small" aria-label="Show the strip as one line" data-agent-action-id={SB_IDS.calStripOneLine} data-agent-effect-class="read_only" onClick={onOneLine}>One line</button></span></div> : null}
    {page.map((entry, index) => {
      const byMonth = new Map(entry.months.map((month) => [month.month, month]));
      return <div key={entry.year} className="sb-yrow">
        <span className="sb-yy">{entry.year}</span>
        {MONTH_NAMES.map((_, at) => {
          const month = at + 1;
          const value = byMonth.get(month);
          const depth = value && value.events > 0 ? value as StripMonth & Partial<StripMonthDepth> : undefined;
          const dd = depth?.colour ? ` sb-dd sb-dd-${depth.colour}${depth.out_of_reach ? " sb-dd-oor" : ""}` : "";
          const key = `${entry.year}-${String(month).padStart(2, "0")}`;
          return <button key={month} type="button" className={`sb-mcell${current === key ? " sb-mcell-cur" : ""}`} aria-label={`${monthLabel(entry.year, month, value)}${monthDepthWords(depth)}`}
            data-agent-action-id={stripMonthId(entry.year, month)} data-agent-effect-class="read_only" onClick={() => onPick(entry.year, month)}>
            {value && value.events > 0 ? <span className={`sb-sd sb-sd${Math.max(0, Math.min(3, value.size))}${dd}`} /> : null}
            {value?.upcoming ? <span className="sb-up" aria-hidden="true">*</span> : null}
          </button>;
        })}
        <span className="sb-yright">
          {index === 0 && offset > 0 ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calNewerYears} data-agent-effect-class="read_only" onClick={() => onOffset(Math.max(0, offset - STRIP_YEARS_OPEN))}>Newer years</button> : null}
          {index === 0 && offset === 0 ? <button type="button" className="sb-btn-small" aria-label="Show the strip as one line" data-agent-action-id={SB_IDS.calStripOneLine} data-agent-effect-class="read_only" onClick={onOneLine}>One line</button> : null}
          {index === page.length - 1 && more ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calMoreYears} data-agent-effect-class="read_only" onClick={() => onOffset(offset + STRIP_YEARS_OPEN)}>More years</button> : null}
        </span>
      </div>;
    })}
  </div>;
}
