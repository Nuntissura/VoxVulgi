import { SB_IDS, groupDigits, idFor } from "./galleryModel";

export function SourceCount({ count, eventId, onOpen }: {
  count?: number;
  eventId?: string;
  onOpen?: () => void;
}) {
  if (count == null) return null;
  const label = `${groupDigits(count)} ${count === 1 ? "source" : "sources"}`;
  const title = "Each account counts once. When no account is known, each distinct source URL counts once.";
  if (!eventId || !onOpen) return <strong title={title}>{label}</strong>;
  return <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.calRowDepth, eventId)} data-agent-effect-class="read_only"
    title={title} aria-label={`${label}. Open event`} data-testid="sb-cal-row-depth"
    onClick={(event) => { event.stopPropagation(); onOpen(); }}>{label}</button>;
}
