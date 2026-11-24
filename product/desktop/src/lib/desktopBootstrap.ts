export type DesktopBootstrapStatus = {
  phase: "verifying_runtime" | "initializing_database" | "ready" | "failed" | "cancelled";
  error: string | null;
};

export async function observeDesktopBootstrap(
  read: () => Promise<DesktopBootstrapStatus>,
  publish: (status: DesktopBootstrapStatus) => void,
  cancelled: () => boolean,
  delay: () => Promise<void> = () => new Promise((resolve) => window.setTimeout(resolve, 500)),
): Promise<void> {
  while (!cancelled()) {
    let status: DesktopBootstrapStatus;
    try {
      status = await read();
      if (!status || !["verifying_runtime", "initializing_database", "ready", "failed", "cancelled"].includes(status.phase)) {
        status = { phase: "failed", error: "Startup returned an invalid readiness status." };
      }
    } catch {
      if (cancelled()) return;
      await delay();
      continue;
    }
    if (cancelled()) return;
    publish(status);
    if (["ready", "failed", "cancelled"].includes(status.phase)) return;
    await delay();
  }
}
