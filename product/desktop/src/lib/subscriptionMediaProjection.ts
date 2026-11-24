import { isProjectionRequestCurrent, type ProjectionRequestIdentity } from "./projectionFreshness";

export function retainUnchangedProjection<T>(previous: T, next: T): T {
  return JSON.stringify(previous) === JSON.stringify(next) ? previous : next;
}

export function beginSubscriptionMediaRequest(
  capturedId: string | null, currentId: string | null, nextGeneration: () => number,
): ProjectionRequestIdentity | null {
  if (capturedId !== currentId) return null;
  return { generation: nextGeneration(), queryKey: capturedId ?? "" };
}

export function subscriptionPageIncludingSelection<T extends { id: string }>(
  matchingRows: T[], limit: number, selectedId: string | null,
): T[] {
  const count = Math.max(0, Math.floor(limit));
  const page = matchingRows.slice(0, count);
  if (!count || !selectedId || page.some((row) => row.id === selectedId)) return page;
  const selected = matchingRows.find((row) => row.id === selectedId);
  return selected ? [selected, ...page.slice(0, count - 1)] : page;
}

export async function loadSubscriptionMediaProjection<T extends {
  downloaded: unknown[]; deleted: unknown[]; pending: unknown[];
}>(
  request: ProjectionRequestIdentity,
  current: () => ProjectionRequestIdentity,
  load: () => Promise<T>,
): Promise<{ kind: "ready"; value: T } | { kind: "failed"; message: string } | { kind: "stale" }> {
  try {
    const value = await load();
    if (!isProjectionRequestCurrent(request, current())) return { kind: "stale" };
    if (!Array.isArray(value?.downloaded) || !Array.isArray(value?.deleted) || !Array.isArray(value?.pending)) {
      throw new Error("The subscription media response was incomplete. Retry loading videos.");
    }
    return { kind: "ready", value };
  } catch (e) {
    return isProjectionRequestCurrent(request, current())
      ? { kind: "failed", message: String(e) }
      : { kind: "stale" };
  }
}

export async function loadSubscriptionSummaryProjection<T extends { id: string }>(
  request: ProjectionRequestIdentity,
  current: () => ProjectionRequestIdentity,
  load: () => Promise<{ rows: T[]; archive: Record<string, number> }>,
): Promise<{ kind: "ready"; value: { rows: T[]; archive: Record<string, number> } } | { kind: "failed"; message: string } | { kind: "stale" }> {
  try {
    const value = await load();
    if (!isProjectionRequestCurrent(request, current())) return { kind: "stale" };
    const nonnegativeIntegerOrNull = (value: unknown) => value === null || (typeof value === "number" && Number.isSafeInteger(value) && value >= 0);
    if (!Array.isArray(value.rows) || value.rows.some((row) => {
      const fields = row as Record<string, unknown>;
      return !fields || typeof fields.id !== "string" || !fields.id.trim() ||
        typeof fields.title !== "string" || typeof fields.source_url !== "string" ||
        !Object.prototype.hasOwnProperty.call(fields, "last_checked_at_ms") || !nonnegativeIntegerOrNull(fields.last_checked_at_ms) ||
        !Object.prototype.hasOwnProperty.call(fields, "upstream_total") || !nonnegativeIntegerOrNull(fields.upstream_total);
    }) ||
      !value.archive || typeof value.archive !== "object" || Array.isArray(value.archive) ||
      Object.values(value.archive).some((count) => !Number.isInteger(count) || count < 0)) {
      throw new Error("The subscription summary response was incomplete. Showing the last confirmed summary.");
    }
    return { kind: "ready", value };
  } catch (e) {
    return isProjectionRequestCurrent(request, current())
      ? { kind: "failed", message: String(e) } : { kind: "stale" };
  }
}
