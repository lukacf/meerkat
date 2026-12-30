// What the page knows of each gateway its host lists, for the gateway strip.
//
// The page reads the experience document of every listed gateway it does
// not show: once when the gateway is listed, then once a minute while the
// tab is visible, and at once when the person comes back to the tab (a
// sign-in at a listed gateway happens in another tab). A read is one GET
// with the browser's own credentials for that gateway; the answer says
// whether the person is signed in there and how many agents they see, and a
// failure says a sign-in is needed, that the gateway refuses pages of other
// origins while its access control is off, or that it cannot be read at
// all. The gateway the page shows is not read here: its own views say what
// it answers.

import React from "react";

import {
  listedGatewayStateOfExperience,
  listedGatewayStateOfFailure,
  type ListedGateway,
  type ListedGatewayState,
} from "../../../packages/console-core/src/listed-gateways";
import { CONSOLE_REST_PATHS } from "./contract";
import { fetchJson } from "./network";

/** How often a listed gateway that is not shown is read while the tab is visible. */
export const LISTED_GATEWAY_READ_INTERVAL_MS = 60_000;

/** How long one read of a listed gateway may take. */
export const LISTED_GATEWAY_READ_TIMEOUT_MS = 15_000;

/** What the page knows of each listed gateway, by the gateway's id. */
export type ListedGatewayStates = Readonly<Record<string, ListedGatewayState>>;

/** One read of a listed gateway: what the page knows of it now. Never rejects. */
export async function readListedGatewayState(
  gateway: ListedGateway,
  timeoutMs = LISTED_GATEWAY_READ_TIMEOUT_MS,
): Promise<ListedGatewayState> {
  try {
    return listedGatewayStateOfExperience(await fetchJson<unknown>(gateway.baseUrl, CONSOLE_REST_PATHS.experience, timeoutMs));
  } catch (error) {
    return listedGatewayStateOfFailure(error);
  }
}

const tabVisible = (): boolean => typeof document === "undefined" || document.visibilityState !== "hidden";

/**
 * The states of the listed gateways, kept current while the component is
 * mounted. `shownId` is the listed gateway the page shows (null for the
 * page's own): it is not read, and its last state stays as it was. A gateway
 * that leaves the list leaves the states with it.
 */
export function useListedGatewayStates(gateways: readonly ListedGateway[], shownId: string | null): ListedGatewayStates {
  const [states, setStates] = React.useState<ListedGatewayStates>({});
  // The list by value: a new array with the same gateways starts nothing again.
  const listKey = gateways.map((gateway) => `${gateway.id}\n${gateway.baseUrl}`).join("\n\n");
  const gatewaysRef = React.useRef(gateways);
  gatewaysRef.current = gateways;
  React.useEffect(() => {
    const listed = gatewaysRef.current;
    const ids = new Set(listed.map((gateway) => gateway.id));
    setStates((current) => {
      const kept = Object.fromEntries(Object.entries(current).filter(([id]) => ids.has(id)));
      return Object.keys(kept).length === Object.keys(current).length ? current : kept;
    });
    const read = listed.filter((gateway) => gateway.id !== shownId);
    if (read.length === 0) return undefined;
    let ended = false;
    // The answer that stands for a gateway is the one to its newest read: a
    // read that answers after a later one was made says what was true
    // before it (a sign-in that has since happened in another tab).
    const newest = new Map<string, number>();
    const readAll = () => {
      for (const gateway of read) {
        const made = (newest.get(gateway.id) ?? 0) + 1;
        newest.set(gateway.id, made);
        void readListedGatewayState(gateway).then((state) => {
          if (ended || newest.get(gateway.id) !== made) return;
          setStates((current) => {
            const known = current[gateway.id];
            const same = known?.kind === state.kind
              && (state.kind !== "signed_in" || (known as { agents?: number }).agents === state.agents);
            return same ? current : { ...current, [gateway.id]: state };
          });
        });
      }
    };
    readAll();
    const timer = window.setInterval(() => { if (tabVisible()) readAll(); }, LISTED_GATEWAY_READ_INTERVAL_MS);
    const onReturn = () => { if (tabVisible()) readAll(); };
    window.addEventListener("focus", onReturn);
    document.addEventListener("visibilitychange", onReturn);
    return () => {
      ended = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", onReturn);
      document.removeEventListener("visibilitychange", onReturn);
    };
  }, [listKey, shownId]);
  return states;
}
