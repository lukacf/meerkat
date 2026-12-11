// The gateways a host lists for its Console, and which one this page shows.
//
// The page's own gateway comes first, then each listed gateway in the
// host's order with what the page knows of it: how many agents the person
// sees there, that a sign-in is needed, that the gateway refuses pages of
// other origins while its access control is off, or that it cannot be read.
// Choosing an entry shows that gateway in this page. Nothing is rendered for
// a host that lists no gateway.

import React from "react";

import type { ListedGateway, ListedGatewayState } from "../../../packages/console-core/src/listed-gateways";

export interface GatewayStripProps {
  /** The name of the page's own gateway. */
  homeName: string;
  gateways: readonly ListedGateway[];
  /** What the page knows of each listed gateway, by its id. */
  states: Readonly<Record<string, ListedGatewayState>>;
  /** The listed gateway this page shows; null for the page's own. */
  shownId: string | null;
  onShow: (id: string | null) => void;
}

/** What the page knows of a listed gateway, in words; empty while it knows nothing yet. */
export function listedGatewayStateWords(state: ListedGatewayState | undefined): string {
  switch (state?.kind) {
    case "signed_in":
      return state.agents === 1 ? "1 agent" : `${state.agents} agents`;
    case "sign_in":
      return "Sign in";
    case "refused":
      return "Access control is off there";
    case "unreachable":
      return "Cannot be read";
    default:
      return "";
  }
}

export function GatewayStrip({ homeName, gateways, states, shownId, onShow }: GatewayStripProps): React.JSX.Element | null {
  if (gateways.length === 0) return null;
  return (
    <nav className="meta-gateway-strip" aria-label="Gateways" data-testid="console-gateway-strip">
      <button
        type="button"
        className="meta-gateway-strip__entry"
        aria-current={shownId === null ? "true" : undefined}
        data-testid="console-gateway-home"
        onClick={() => onShow(null)}
      >
        <span className="meta-gateway-strip__name">{homeName}</span>
      </button>
      {gateways.map((gateway) => {
        const shown = shownId === gateway.id;
        const state = states[gateway.id];
        // The gateway shown says what it answers in its own views.
        const words = shown ? "" : listedGatewayStateWords(state);
        // The name and the words stand side by side with no space between
        // them in the markup: a person who hears the entry is told them
        // apart.
        const heard = words ? `${gateway.name}, ${words}` : undefined;
        return (
          <button
            key={gateway.id}
            type="button"
            className="meta-gateway-strip__entry"
            aria-current={shown ? "true" : undefined}
            aria-label={heard}
            data-testid={`console-gateway-${gateway.id}`}
            data-state={shown ? "shown" : state?.kind ?? "loading"}
            title={gateway.baseUrl}
            onClick={() => onShow(gateway.id)}
          >
            <span className="meta-gateway-strip__name">{gateway.name}</span>
            {words ? <span className="meta-gateway-strip__state">{words}</span> : null}
          </button>
        );
      })}
    </nav>
  );
}
