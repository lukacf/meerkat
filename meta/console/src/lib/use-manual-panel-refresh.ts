import * as React from "react";

/** One header action can read several resources. Share its progress across
 * docked copies, independently of background polling. Each resource owns
 * its error UI. Only the current team or caller's request can clear it. */
export function useManualPanelRefresh(scope: string, read: () => Promise<unknown>) {
  const active = React.useRef<{ scope: string } | null>(null);
  const [pending, setPending] = React.useState<string | null>(null);
  const refresh = async () => {
    if (active.current?.scope === scope) return;
    const request = { scope };
    active.current = request;
    setPending(scope);
    try {
      await read();
    } finally {
      if (active.current === request) {
        active.current = null;
        setPending(null);
      }
    }
  };
  return { refreshing: pending === scope, refresh };
}
