import { SB_IDS, idFor } from "./galleryModel";
import { GLYPHS, labelText, markTitle, type Depth, type DepthColour } from "./coloursApi";

/**
 * WP-0363 depth mark (VV-0363-POLICY-008, 017; TD-031; decisions row, colour-tokens; interface.glyphs.row_mark): a glyph drawn by
 * CSS (hidden from assistive technology) and the label words only. On a calendar row it is a button whose title and accessible
 * name are "{label}. {sentence}" and " As of {day}."; pressing it opens the event page. On the event page it is plain text.
 */
export function DepthMark({ depth, colour, reason, eventId, onOpen }: {
  depth: Depth;
  colour: DepthColour;
  reason: string | null;
  /** With an event id and onOpen the mark is the row's button; without, plain text. */
  eventId?: string;
  onOpen?: () => void;
}) {
  const label = labelText(depth);
  const glyph = <span className={`sb-dg sb-dg-${GLYPHS[depth.label] ?? "notstarted"}`} aria-hidden="true" />;
  if (!eventId || !onOpen) {
    return <span className={`sb-dchip sb-dchip-${colour}`} data-depth-label={depth.label} data-depth-colour={colour}>{glyph}{label}</span>;
  }
  const title = markTitle(depth, reason);
  return <button type="button" className={`sb-dchip sb-dchip-${colour}`} data-agent-action-id={idFor(SB_IDS.calRowDepth, eventId)} data-agent-effect-class="read_only"
    title={title} aria-label={title} data-testid="sb-cal-row-depth" data-depth-label={depth.label} data-depth-colour={colour}
    onClick={(event) => { event.stopPropagation(); onOpen(); }}>{glyph}{label}</button>;
}
