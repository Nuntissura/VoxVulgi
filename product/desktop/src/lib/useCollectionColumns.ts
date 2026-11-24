import { useCallback, useEffect, useState } from "react";

export function useCollectionColumns(minimumWidth: number) {
  const [element, setElement] = useState<HTMLElement | null>(null);
  const [columns, setColumns] = useState(1);
  useEffect(() => {
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => setColumns(Math.max(1, Math.floor(entry.contentRect.width / minimumWidth))));
    observer.observe(element);
    return () => observer.disconnect();
  }, [element, minimumWidth]);
  return { columns, ref: useCallback((next: HTMLDivElement | null) => setElement(next), []) };
}
