import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";

type Playback = { kind: "loading" } | { kind: "ready"; url: string } | { kind: "failed"; message: string };

export function MediaLibraryPlayback({ itemId, path, mediaKind }: { itemId: string; path: string; mediaKind: "video" | "audio" | "image" }) {
  const [playback, setPlayback] = useState<Playback>({ kind: "loading" });
  useEffect(() => {
    let active = true;
    void invoke<string>("media_asset_allow", { itemId, path }).then((allowed) => {
      if (active) setPlayback({ kind: "ready", url: convertFileSrc(allowed) });
    }).catch((failure: unknown) => {
      if (active) setPlayback({ kind: "failed", message: String(failure) });
    });
    return () => { active = false; };
  }, [itemId, path]);

  if (playback.kind === "loading") return <p role="status">Opening preview…</p>;
  if (playback.kind === "failed") return <p role="alert">Preview unavailable. Use Open file to try your external player. {playback.message}</p>;
  const failed = () => setPlayback({ kind: "failed", message: "The built-in player could not read this file." });
  if (mediaKind === "image") return <img className="media-library-inline-playback" alt="File preview" src={playback.url} onError={failed} />;
  if (mediaKind === "audio") return <audio className="media-library-inline-playback" aria-label="Audio preview" controls preload="metadata" src={playback.url} onError={failed} />;
  return <video className="media-library-inline-playback" aria-label="Video preview" controls preload="metadata" src={playback.url} onError={failed} />;
}
