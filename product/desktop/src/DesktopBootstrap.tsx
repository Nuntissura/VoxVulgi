import { lazy, Suspense, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { observeDesktopBootstrap, type DesktopBootstrapStatus } from "./lib/desktopBootstrap";

import { hydrateUiPreferences } from "./lib/persist";
import { startDesktopFontScalePreparation } from "./lib/fontScale";

const App = lazy(() => import("./App"));
const initial: DesktopBootstrapStatus = { phase: "verifying_runtime", error: null };

export default function DesktopBootstrap() {
  const [status, setStatus] = useState<DesktopBootstrapStatus>(initial);
  useEffect(() => {
    let cancelled = false;
    let preferencesFailed = false;
    const fontScale = startDesktopFontScalePreparation();
    const preferencesReady = hydrateUiPreferences();
    // Attach failure handling immediately, even while native runtime verification is pending.
    void preferencesReady.catch(() => {
      preferencesFailed = true;
      if (!cancelled) setStatus({ phase: "failed", error: "Saved interface preferences could not be loaded. Close VoxVulgi and retry; saved values were retained." });
    });
    void observeDesktopBootstrap(
      () => invoke<DesktopBootstrapStatus>("desktop_bootstrap_status"),
      (next) => {
        if (preferencesFailed) return;
        if (next.phase === "ready") {
          void preferencesReady.then(() => fontScale.applyWhenReady()).then((applied) => {
            if (applied && !cancelled) setStatus(next);
          }).catch(() => {
            if (!cancelled) setStatus({ phase: "failed", error: "Startup appearance preparation failed. Close VoxVulgi and reopen it to retry; saved preferences were retained." });
          });
        } else {
          if (next.phase === "failed" || next.phase === "cancelled") fontScale.cancel();
          setStatus(next);
        }
      },
      () => cancelled,
    );
    return () => { cancelled = true; fontScale.cancel(); };
  }, []);

  if (status.phase === "ready") return <Suspense fallback={<StartupStatus status={status} />}><App /></Suspense>;
  return <StartupStatus status={status} />;
}

function StartupStatus({ status }: { status: DesktopBootstrapStatus }) {
  const failed = status.phase === "failed";
  const message = failed ? "VoxVulgi could not finish startup." : status.phase === "initializing_database"
    ? "Preparing your library…" : status.phase === "ready" ? "Opening VoxVulgi…"
    : status.phase === "cancelled" ? "Closing VoxVulgi…" : "Verifying the installed runtime…";
  return <main style={{ minHeight: "100vh", boxSizing: "border-box", padding: "24px", background: "#151412", color: "#f4eee5", fontFamily: "system-ui, sans-serif" }}>
    <div style={{ display: "flex", justifyContent: "space-between", gap: "16px", alignItems: "center" }}>
      <strong>VoxVulgi</strong>
      <button type="button" onClick={() => { void invoke("window_close"); }} aria-label="Close VoxVulgi">Close</button>
    </div>
    <p role={failed ? "alert" : "status"}>{message}</p>
    {!failed && status.phase !== "cancelled" && <p>Checking files can take a moment. You can close the app while it starts.</p>}
    {status.error && <p style={{ overflowWrap: "anywhere" }}>{status.error}</p>}
  </main>;
}
