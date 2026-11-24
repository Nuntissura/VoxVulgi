export async function loadCompleteItemJobs<T extends { id: string }>(
  loadPage: (offset: number, limit: number) => Promise<T[]>,
  isCurrent: () => boolean,
): Promise<T[] | null> {
  const items = new Map<string, T>();
  const pageSize = 500;
  for (let offset = 0; isCurrent(); offset += pageSize) {
    const page = await loadPage(offset, pageSize);
    if (!isCurrent()) return null;
    const previousSize = items.size;
    for (const item of page) items.set(item.id, item);
    if (page.length < pageSize) return [...items.values()];
    if (items.size === previousSize) throw new Error("Job history changed while loading; refresh to retry");
  }
  return null;
}
