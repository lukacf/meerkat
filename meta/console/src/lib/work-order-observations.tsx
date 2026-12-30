import React from "react";
import { jsonRpcErrorCode } from "./errors";
import type { WorkGraphSnapshotResult } from "../types";
import type { HandoffContext } from "./handoff-standing";
import { WORKGRAPH_SNAPSHOT_LIMIT } from "./workgraph-layout";
import { readWorkGraphLedger } from "./workgraph-read";

/** One mount per caller, team and incarnation. The list asks for these
 * observations on its own reads. Neither answer can stand in for the other. */
export function WorkOrderObservations({
  mobId, readStanding, readSnapshot, children,
}: {
  mobId?: string;
  readStanding?: (mobId: string) => Promise<unknown>;
  readSnapshot?: (params: Record<string, unknown>) => Promise<WorkGraphSnapshotResult | null>;
  children: (context: HandoffContext) => React.ReactNode;
}) {
  const scope = JSON.stringify([mobId, !!readStanding, !!readSnapshot]);
  const [facts, setFacts] = React.useState<HandoffContext & { scope?: string }>({});
  const serial = React.useRef(0);
  const requested = React.useRef(false);
  React.useLayoutEffect(() => () => { serial.current++; }, []);
  const refresh = () => {
    const visit = ++serial.current;
    setFacts({ scope, workRead: readSnapshot && requested.current ? "loading" : undefined });
    const current = () => visit === serial.current;
    if (readStanding && mobId) {
      void readStanding(mobId).then(standing => {
        if (current()) setFacts(held => ({ ...held, standing }));
      }, () => {});
    }
    if (readSnapshot && requested.current) {
      void readWorkGraphLedger(async params => {
        if (!current()) throw new Error("Work order read superseded.");
        return readSnapshot({ ...params });
      }, WORKGRAPH_SNAPSHOT_LIMIT).then(ledger => {
        if (!current()) return;
        if (!ledger.capturedAt || ledger.moved) {
          setFacts(held => ({ ...held, workRead: "unavailable" }));
          return;
        }
        const graph = {
          ...ledger, events: [], unavailable: false, error: null, denied: false,
          finishedCounts: null,
        };
        setFacts(held => ({ ...held, graph, workRead: undefined }));
      }, error => {
        if (!current()) return;
        const workRead = jsonRpcErrorCode(error) === -32030 ? "denied" : "unavailable";
        setFacts(held => ({ ...held, workRead }));
      });
    }
  };
  // Changing availability clears the observation without remounting the
  // orders panel. Remounting it would reread orders on a sleeping team.
  const previous = React.useRef(scope);
  React.useLayoutEffect(() => {
    if (scope === previous.current) return;
    previous.current = scope;
    requested.current = false;
    refresh();
  });
  const checkWork = readSnapshot ? () => {
    requested.current = true;
    refresh();
  } : undefined;
  return <>{children({ ...(facts.scope === scope ? facts : {}), mobId, refresh, checkWork })}</>;
}
