import { useLayoutEffect, useRef } from "react";

export function observeHeaderChromeBounds(header: HTMLElement): () => void {
  const sections = [...header.querySelectorAll<HTMLElement>(".topbar-main, .module-navigation-group")];
  let frame: number | null = null;
  let lastHeight = -1;
  let lastRise = -1;
  const measure = () => {
    frame = null;
    const top = header.getBoundingClientRect().top;
    const height = Math.ceil(Math.max(top, ...sections.map((section) => section.getBoundingClientRect().bottom)) - top + 8);
    const main = sections.find((section) => section.classList.contains("topbar-main"));
    const group = sections.find((section) => section.classList.contains("module-navigation-group"));
    const rise = main && group ? Math.max(0, Math.ceil(group.getBoundingClientRect().top - main.getBoundingClientRect().top + 4)) : 0;
    if (height !== lastHeight) {
      lastHeight = height;
      header.style.setProperty("--header-base-height", `${height}px`);
    }
    if (rise !== lastRise) {
      lastRise = rise;
      header.style.setProperty("--header-screen-rise", `${rise}px`);
    }
  };
  const observer = new ResizeObserver(() => {
    if (frame === null) frame = window.requestAnimationFrame(measure);
  });
  for (const section of sections) observer.observe(section);
  measure();
  return () => {
    observer.disconnect();
    if (frame !== null) window.cancelAnimationFrame(frame);
  };
}

export function useHeaderChromeBounds() {
  const ref = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (ref.current) return observeHeaderChromeBounds(ref.current);
  }, []);
  return ref;
}
