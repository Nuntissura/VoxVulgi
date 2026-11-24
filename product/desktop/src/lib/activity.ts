import { useEffect, useRef, useState } from "react";

type PollingLoopOptions = {
  enabled: boolean;
  intervalMs: number;
  immediate?: boolean;
  initialDelayMs?: number;
};

type DesktopActivity = {
  documentVisible: boolean;
  windowFocused: boolean;
  active: boolean;
};

function readDesktopActivity(): DesktopActivity {
  if (typeof document === "undefined") {
    return {
      documentVisible: true,
      windowFocused: true,
      active: true,
    };
  }
  const documentVisible = !document.hidden;
  const windowFocused = typeof document.hasFocus === "function" ? document.hasFocus() : true;
  return {
    documentVisible,
    windowFocused,
    active: documentVisible && windowFocused,
  };
}

export function useDesktopActivity(): DesktopActivity {
  const [activity, setActivity] = useState<DesktopActivity>(() => readDesktopActivity());

  useEffect(() => {
    const update = () => setActivity(readDesktopActivity());
    document.addEventListener("visibilitychange", update);
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    return () => {
      document.removeEventListener("visibilitychange", update);
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
    };
  }, []);

  return activity;
}

export function usePageActivity(pageVisible = true): boolean {
  const activity = useDesktopActivity();
  return pageVisible && activity.active;
}

export function usePollingLoop(
  callback: (signal: AbortSignal) => void | Promise<void>,
  { enabled, intervalMs, immediate = true, initialDelayMs }: PollingLoopOptions,
): void {
  const callbackRef = useRef(callback);
  const inFlight = useRef<Promise<void> | null>(null);

  useEffect(() => {
    callbackRef.current = callback;
  }, [callback]);

  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    const { signal } = controller;
    let timeoutId: number | null = null;

    const schedule = (delayMs: number) => {
      timeoutId = window.setTimeout(async () => {
        timeoutId = null;
        const previous = inFlight.current;
        if (previous) await previous;
        if (signal.aborted) return;

        const request = (async () => {
          try {
            await callbackRef.current(signal);
          } catch {
            // The caller owns its error display. The next poll still needs to run.
          }
        })();
        inFlight.current = request;
        await request;
        if (inFlight.current === request) inFlight.current = null;
        if (!signal.aborted) schedule(intervalMs);
      }, delayMs);
    };

    schedule(initialDelayMs ?? (immediate ? 0 : intervalMs));
    return () => {
      controller.abort();
      if (timeoutId !== null) {
        window.clearTimeout(timeoutId);
      }
    };
  }, [enabled, immediate, initialDelayMs, intervalMs]);
}
