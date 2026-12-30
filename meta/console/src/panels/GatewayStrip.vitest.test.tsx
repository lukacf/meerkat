import React from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ListedGateway, ListedGatewayState } from "../../../packages/console-core/src/listed-gateways";
import { GatewayStrip, listedGatewayStateWords } from "./GatewayStrip";

const EAST: ListedGateway = { id: "east", name: "East operations", baseUrl: "https://east.example.test" };
const WEST: ListedGateway = { id: "west", name: "West operations", baseUrl: "https://west.example.test" };

afterEach(cleanup);

describe("the words for what the page knows of a listed gateway", () => {
  it.each<[ListedGatewayState | undefined, string]>([
    [{ kind: "signed_in", agents: 0 }, "0 agents"],
    [{ kind: "signed_in", agents: 1 }, "1 agent"],
    [{ kind: "signed_in", agents: 12 }, "12 agents"],
    [{ kind: "sign_in" }, "Sign in"],
    [{ kind: "refused" }, "Access control is off there"],
    [{ kind: "unreachable" }, "Cannot be read"],
    [{ kind: "loading" }, ""],
    [undefined, ""],
  ])("%j reads %j", (state, words) => {
    expect(listedGatewayStateWords(state)).toBe(words);
  });
});

describe("the gateway strip", () => {
  it("is not rendered for a host that lists no gateway", () => {
    const view = render(<GatewayStrip homeName="Home operations" gateways={[]} states={{}} shownId={null} onShow={() => {}} />);
    expect(view.container.innerHTML).toBe("");
  });

  it("names the page's own gateway first, then each listed gateway in the host's order with what the page knows of it", () => {
    render(
      <GatewayStrip
        homeName="Home operations"
        gateways={[EAST, WEST]}
        states={{ east: { kind: "signed_in", agents: 3 }, west: { kind: "sign_in" } }}
        shownId={null}
        onShow={() => {}}
      />,
    );
    const entries = Array.from(screen.getByTestId("console-gateway-strip").querySelectorAll("button"));
    expect(entries.map((entry) => entry.getAttribute("data-testid"))).toEqual(["console-gateway-home", "console-gateway-east", "console-gateway-west"]);
    expect(entries.map((entry) => entry.textContent)).toEqual(["Home operations", "East operations3 agents", "West operationsSign in"]);
    expect(entries.map((entry) => entry.getAttribute("aria-current"))).toEqual(["true", null, null]);
    expect(screen.getByTestId("console-gateway-east").getAttribute("data-state")).toBe("signed_in");
    expect(screen.getByTestId("console-gateway-west").getAttribute("data-state")).toBe("sign_in");
    // A person reads the name; the address is there for the one who asks.
    expect(screen.getByTestId("console-gateway-east").getAttribute("title")).toBe("https://east.example.test");
  });

  it("marks the gateway shown, and leaves its state to that gateway's own views", () => {
    render(
      <GatewayStrip
        homeName="Home operations"
        gateways={[EAST, WEST]}
        states={{ east: { kind: "signed_in", agents: 3 } }}
        shownId="east"
        onShow={() => {}}
      />,
    );
    expect(screen.getByTestId("console-gateway-home").getAttribute("aria-current")).toBeNull();
    const east = screen.getByTestId("console-gateway-east");
    expect(east.getAttribute("aria-current")).toBe("true");
    expect(east.getAttribute("data-state")).toBe("shown");
    expect(east.textContent).toBe("East operations");
    // A gateway the page has not read yet says nothing of itself.
    const west = screen.getByTestId("console-gateway-west");
    expect(west.getAttribute("data-state")).toBe("loading");
    expect(west.textContent).toBe("West operations");
  });

  it("names each entry for a person who hears it: the gateway's name, then what the page knows of it", () => {
    render(
      <GatewayStrip
        homeName="Home operations"
        gateways={[EAST, WEST]}
        states={{ east: { kind: "signed_in", agents: 3 }, west: { kind: "sign_in" } }}
        shownId={null}
        onShow={() => {}}
      />,
    );
    // The two parts of an entry stand side by side with no space between
    // them in the markup: the name a person hears keeps them apart.
    expect(screen.getByRole("button", { name: "Home operations" })).toBe(screen.getByTestId("console-gateway-home"));
    expect(screen.getByRole("button", { name: "East operations, 3 agents" })).toBe(screen.getByTestId("console-gateway-east"));
    expect(screen.getByRole("button", { name: "West operations, Sign in" })).toBe(screen.getByTestId("console-gateway-west"));
  });

  it("names the gateway shown, and one the page has not read, by its name alone", () => {
    render(<GatewayStrip homeName="Home operations" gateways={[EAST, WEST]} states={{ east: { kind: "signed_in", agents: 3 } }} shownId="east" onShow={() => {}} />);
    expect(screen.getByRole("button", { name: "East operations" })).toBe(screen.getByTestId("console-gateway-east"));
    expect(screen.getByRole("button", { name: "West operations" })).toBe(screen.getByTestId("console-gateway-west"));
    expect(screen.getByTestId("console-gateway-east").getAttribute("aria-label")).toBeNull();
  });

  it("roves the full list without switching and searches same-prefix names by address and state", () => {
    const onShow = vi.fn();
    const gateways = Array.from({ length: 16 }, (_, index) => ({
      id: `region-${index}`,
      name: `Regional operations and planning team ${index}`,
      baseUrl: `https://site${index}.example.test`,
    }));
    render(<GatewayStrip
      homeName="Home operations" gateways={gateways} states={{ "region-15": { kind: "sign_in" } }}
      shownId="region-9" onShow={onShow}
    />);
    const selected = screen.getByTestId("console-gateway-region-9");
    const last = screen.getByTestId("console-gateway-region-15");
    const home = screen.getByTestId("console-gateway-home");
    fireEvent.keyDown(selected, { key: "End" });
    expect(document.activeElement).toBe(last);
    expect(last.tabIndex).toBe(0);
    expect(selected.tabIndex).toBe(-1);
    fireEvent.keyDown(last, { key: "ArrowRight" });
    expect(document.activeElement).toBe(home);
    fireEvent.keyDown(home, { key: "ArrowLeft", altKey: true });
    expect(document.activeElement).toBe(home);
    expect(selected.getAttribute("aria-current")).toBe("true");
    expect(onShow).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Find gateway" }));
    const search = screen.getByRole("combobox", { name: "Search gateways" });
    fireEvent.change(search, { target: { value: "site15 SIGN" } });
    expect(screen.getAllByRole("option")).toHaveLength(1);
    fireEvent.keyDown(search, { key: "Enter" });
    expect(onShow.mock.calls).toEqual([["region-15"]]);
  });

  it("asks for the gateway a person chooses: a listed one by its id, the page's own by null", () => {
    const onShow = vi.fn();
    render(<GatewayStrip homeName="Home operations" gateways={[EAST, WEST]} states={{}} shownId="east" onShow={onShow} />);
    fireEvent.click(screen.getByTestId("console-gateway-west"));
    fireEvent.click(screen.getByTestId("console-gateway-home"));
    fireEvent.click(screen.getByTestId("console-gateway-east"));
    expect(onShow.mock.calls).toEqual([["west"], [null], ["east"]]);
  });
});
