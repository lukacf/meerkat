// The gateways a host lists for its Console, and which one this page shows.
//
// The page's own gateway comes first, then each listed gateway in the
// host's order with what the page knows of it: how many agents the person
// sees there, that a sign-in is needed, that the gateway refuses pages of
// other origins while its access control is off, or that it cannot be read.
// Choosing an entry shows that gateway in this page. Nothing is rendered for
// a host that lists no gateway.

import React from "react";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { useOverflowStrip } from "../../../packages/console-components/src/panel-kit/overflow-strip";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";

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
  /** Keep keyboard focus through a gateway switch and its loading frame. */
  focusOnSwitch?: React.RefObject<boolean>;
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

export function GatewayStrip({ homeName, gateways, states, shownId, onShow, focusOnSwitch }: GatewayStripProps): React.JSX.Element | null {
  const [focused, setFocused] = React.useState<string>();
  const current = shownId ?? "";
  const tabStop = focused && !gateways.some(gateway => gateway.id === focused) ? current : focused ?? current;
  const strip = useOverflowStrip<HTMLDivElement>(gateways.length, tabStop, 'button[tabindex="0"]');
  const choices = React.useCallback(() => [
    { key: "", label: homeName, detail: "Home gateway", search: `${homeName} home`.toLowerCase() },
    ...gateways.map(({ id, name, baseUrl }) => {
      const status = id === shownId ? "Current gateway" : listedGatewayStateWords(states[id]);
      const detail = status ? `${baseUrl} · ${status}` : baseUrl;
      return { key: id, label: name, detail, search: `${name} ${id} ${detail}`.toLowerCase() };
    }),
  ], [homeName, gateways, states, shownId]);
  React.useLayoutEffect(() => {
    const list = strip.ref.current;
    if (list && focusOnSwitch?.current && list.ownerDocument.activeElement === list.ownerDocument.body) {
      list.querySelector<HTMLButtonElement>('[aria-current="true"]')?.focus({ preventScroll: true });
    }
  }, [current, strip.ref, focusOnSwitch]);

  if (gateways.length === 0) return null;
  const show = (key: string) => {
    if (focusOnSwitch) focusOnSwitch.current = key !== current;
    onShow(key || null);
  };
  const move = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.altKey || event.metaKey || event.ctrlKey || event.nativeEvent.isComposing) return;
    const entries = Array.from(event.currentTarget.querySelectorAll("button"));
    const index = entries.indexOf(event.target as HTMLButtonElement);
    if (index < 0) return;
    let next;
    switch (event.key) {
      case "ArrowLeft": next = (index + entries.length - 1) % entries.length; break;
      case "ArrowRight": next = (index + 1) % entries.length; break;
      case "Home": next = 0; break;
      case "End": next = entries.length - 1; break;
      default: return;
    }
    event.preventDefault();
    event.stopPropagation();
    entries[next].focus({ preventScroll: true });
  };
  const entry = (key: string, name: string, url?: string) => {
    const shown = key === current;
    const state = states[key];
    const words = !key || shown ? "" : listedGatewayStateWords(state);
    return (
      <button
        key={key}
        type="button"
        className="meta-gateway-strip__entry"
        aria-current={shown ? "true" : undefined}
        aria-label={words ? `${name}, ${words}` : undefined}
        tabIndex={tabStop === key ? 0 : -1}
        data-testid={`console-gateway-${key || "home"}`}
        data-state={!key ? undefined : shown ? "shown" : state?.kind ?? "loading"}
        title={url ?? name}
        onFocus={() => setFocused(key)}
        onClick={() => show(key)}
      >
        <span className="meta-gateway-strip__name"><NumberedName>{name}</NumberedName></span>
        {words && <span className="meta-gateway-strip__state">{words}</span>}
      </button>
    );
  };
  return (
    <nav className="meta-gateway-nav" aria-label="Gateways">
      <div
        {...strip}
        className="meta-gateway-strip cc-overflow-strip"
        data-testid="console-gateway-strip"
        role="toolbar"
        aria-label="Switch gateway"
        onKeyDown={move}
        onBlur={event => {
          const NodeType = event.currentTarget.ownerDocument.defaultView?.Node;
          if (!NodeType || !(event.relatedTarget instanceof NodeType) || !event.currentTarget.contains(event.relatedTarget)) {
            setFocused(undefined);
            if (focusOnSwitch) focusOnSwitch.current = false;
          }
        }}
      >
        {entry("", homeName)}
        {gateways.map(({ id, name, baseUrl }) => entry(id, name, baseUrl))}
      </div>
      <SearchPicker
        noun="gateway" label="Find gateway" caption="Find gateway" searchIcon
        value={current} choices={choices} onChange={show}
        className="meta-gateway-strip__find" testId="console-gateway-find"
      />
    </nav>
  );
}
