import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ThumbnailRequests } from "../../lib/thumbnailRequests";

const requests = new ThumbnailRequests((itemId) => invoke<string | null>("library_thumbnail_data_url", { itemId }));

export function ThumbnailPreview({ itemId, path, fit = "cover", width = 84, height = 48 }: { itemId: string; path: string | null; fit?: "cover" | "contain"; width?: number; height?: number }) {
  const element = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [src, setSrc] = useState("");
  useEffect(() => {
    const target = element.current;
    if (!target) return;
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting), { rootMargin: "80px" });
    observer.observe(target);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    setSrc("");
    if (!visible) return;
    return requests.subscribe(`${itemId}|${path ?? ""}`, itemId, setSrc);
  }, [visible, itemId, path]);
  return <span ref={element} style={{ display: "inline-block", width, height, flexShrink: 0, borderRadius: 8, background: "#dbe4f2", overflow: "hidden" }}>
    {src ? <img onError={() => setSrc("")} alt="Thumbnail" src={src} loading="lazy" style={{ width: "100%", height: "100%", objectFit: fit }} /> : <span className="library-thumbnail-fallback" aria-label="No preview">▧</span>}
  </span>;
}
