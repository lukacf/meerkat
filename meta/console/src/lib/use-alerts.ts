import React from "react";
import {
  createAlertResource,
  type AlertAcknowledgeParams,
  type AlertResource,
  type AlertSnapshot,
} from "../../../packages/console-core/src/pending-alerts";
import type { AlertsView } from "../../../packages/console-components/src/conversation/alert-card";

/**
 * The agents' open alerts (`meta/gating/alerts`) for one scope (principal
 * and runtime), and how this console acknowledges them. The gateway decides
 * as the signed-in person the connection names, so a caller who is no
 * person reads the alerts and sends nothing.
 *
 * Undefined while disabled and until the scope's own resource has published:
 * a scope change hides the previous scope's alerts before effects run.
 */
export function useAlerts(input: {
  scopeKey: string;
  /** The controller the reads go through; a new one starts a new resource. */
  owner: unknown;
  enabled: boolean;
  readOnly: boolean;
  /** Why `readOnly` holds, when the caller could acknowledge by signing in. */
  readOnlyReason?: "sign_in";
  /** Reads the open alerts (the `listAlerts` command's result). */
  load(signal: AbortSignal): Promise<unknown>;
  /** Sends one acknowledgement (the `decideGating` command's result). */
  decide(params: AlertAcknowledgeParams, signal: AbortSignal): Promise<unknown>;
}): AlertsView | undefined {
  const { scopeKey, owner, enabled, readOnly, readOnlyReason } = input;
  const calls = React.useRef(input);
  calls.current = input;
  const resourceRef = React.useRef<AlertResource | null>(null);
  const [published, setPublished] = React.useState<{ owner: unknown; snapshot: AlertSnapshot }>();
  React.useEffect(() => {
    setPublished(undefined);
    if (!enabled) return;
    const resource = createAlertResource({
      scopeKey,
      readOnly,
      ...(readOnly && readOnlyReason ? { readOnlyReason } : {}),
      load: (signal) => calls.current.load(signal),
      decide: (params, signal) => calls.current.decide(params, signal),
    });
    resourceRef.current = resource;
    const publish = () => setPublished({ owner, snapshot: resource.getSnapshot() });
    const unsubscribe = resource.subscribe(publish);
    publish();
    return () => {
      unsubscribe(); resource.dispose();
      if (resourceRef.current === resource) resourceRef.current = null;
    };
  }, [scopeKey, owner, enabled, readOnly, readOnlyReason]);
  const snapshot = published?.owner === owner && published.snapshot.scopeKey === scopeKey ? published.snapshot : undefined;
  return React.useMemo<AlertsView | undefined>(() => (snapshot ? {
    snapshot,
    onAcknowledge: (pendingId) => resourceRef.current?.acknowledge(pendingId),
    onRefresh: () => resourceRef.current?.refresh(),
  } : undefined), [snapshot]);
}
