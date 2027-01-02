import React from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import * as turnWindow from "../panels/transcript-window";
import * as adapters from "./adapters";
import type { MetaConsoleTransport } from "./headless";

// The first pane of a first load: with no saved layout and no first view the
// config names, it opens Today instead of an empty pane. Saved layouts and
// configured first views keep their meaning.

const namespace = "runtime/realm/first-pane";
const identity = "identity:first-pane-agent";

function transport(layout?: Record<string, unknown>): MetaConsoleTransport {
  return {
    loadExperience: async () => ({
      runtime_id: "first-pane-test",
      ...(layout ? { console_config: { layout } } : {}),
      agent_sidebar: { live_snapshot: { agents: [{ identity, member_id: identity, agent_id: identity, label: "First pane agent", kind: "member", state: "running", addressable: true, affordances: { can_send_message: true }, model_capabilities: { image_input: false } }] } },
      activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: ["meta/console/timeline"] }) as never,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {},
    send: vi.fn(),
    executeCommand: async () => ({ result: {} }) as never,
    upload: async () => ({ blob_id: "blob" }) as never,
    blobUrl: (id) => `/blobs/${id}`,
  };
}

beforeEach(() => {
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
  let pending = Promise.resolve();
  Object.defineProperty(navigator, "locks", { configurable: true, value: { request: (_key: string, callback: () => unknown) => {
    const next = pending.then(callback); pending = next.then(() => {}, () => {}); return next;
  } } });
});

afterEach(async () => {
  await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
  cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals();
});

describe("the first pane of a first load", () => {
  it("opens Today when no layout is saved and the config names no first view", async () => {
    render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={transport()} />);
    await screen.findByTestId("timeline-panel");
    expect(screen.queryByText("Browse views and agents")).toBeNull();
  });

  it("keeps a first view the config names", async () => {
    render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={transport({ initial_control: "logs" })} />);
    await screen.findByTestId("logs-panel");
    expect(screen.queryByTestId("timeline-panel")).toBeNull();
  });

  it("starts the selected history before workbench layout and mounts without waiting for the reply", async () => {
    const connection = transport({ initial_agent: identity });
    const reads: string[] = [];
    let release!: () => void;
    const pending = new Promise<void>(resolve => { release = resolve; });
    connection.queryTimeline = async input => {
      if (input.identity) {
        reads.push(document.querySelector("[data-console-workbench]") ? "mounted" : input.identity);
        await pending;
      }
      return { frames: [], available: true };
    };
    await act(async () => {
      render(<React.StrictMode><ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} /></React.StrictMode>);
    });
    expect(screen.getByTestId(`chat-pane:${identity}`)).toBeInTheDocument();
    expect(reads).toEqual([identity]);
    await act(async () => { release(); await pending; });
    expect(reads).toEqual([identity]);
  });

  it.each(["configured", "saved", "repeated ID"])("starts one automatic history read before the %s chat mounts", async (source) => {
    if (source !== "configured") {
      const panels = (source === "saved" ? [identity] : ["identity:stale", identity]).map(id => ({
        id: "panel-1",
        mode: "console",
        target: { id, kind: "agent-chat", memberId: id, identity: id, title: "Saved" },
      }));
      window.localStorage.setItem(`meta-console-dock-state:${namespace}`, JSON.stringify({
        tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-1" } }],
        panels,
        activeTabId: "tab-1", focusedPanelId: "panel-1",
      }));
    }
    const connection = transport(source === "configured" ? { initial_agent: identity } : undefined);
    if (source === "repeated ID") {
      const load = connection.loadExperience;
      connection.loadExperience = async (...args) => {
        const experience = await load(...args);
        const agents = experience.agent_sidebar.live_snapshot.agents;
        const stale = "identity:stale";
        agents.push({ ...agents[0], identity: stale, member_id: stale, agent_id: stale, label: "Other" });
        return experience;
      };
    }
    const reads: unknown[] = [];
    connection.queryTimeline = async input => {
      if (input.identity) reads.push({
        identity: input.identity, mode: input.mode, limit: input.limit, automatic: input.automatic,
        mounted: !!screen.queryByTestId(`chat-pane:${input.identity}`),
      });
      return { frames: [], available: true };
    };
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(screen.getByTestId(`chat-pane:${identity}`)).toBeInTheDocument();
    expect(reads).toEqual([{ identity, mode: "recent", limit: 200, automatic: true, mounted: false }]);
  });

  it.each(["roster", "chat"])("starts only one visible chat before mounting a saved split with %s focus", async focus => {
    const other = "identity:other";
    const hidden = "identity:hidden";
    const stale = "identity:stale";
    const chat = (id: string, memberId: string) => ({
      id, mode: "console",
      target: { id: memberId, kind: "agent-chat", memberId, identity: memberId, title: memberId },
    });
    const panel = (panelId: string) => ({ kind: "panel", panelId });
    window.localStorage.setItem(`meta-console-dock-state:${namespace}`, JSON.stringify({
      tabs: [
        { id: "background", presetId: "single", layout: panel("hidden") },
        { id: "active", presetId: "two_columns", layout: {
          kind: "split", id: "split", direction: "horizontal", ratio: 0.5,
          first: panel("beside"), second: panel("focused"),
        } },
      ],
      panels: [
        chat("hidden", hidden),
        chat("beside", stale),
        chat("beside", identity),
        focus === "chat" ? chat("focused", other)
          : { id: "focused", mode: "console", target: { id: "roster", kind: "roster", title: "Roster" } },
      ],
      activeTabId: "active", focusedPanelId: "focused",
    }));
    const connection = transport();
    const load = connection.loadExperience;
    connection.loadExperience = async (...args) => {
      const experience = await load(...args);
      const agents = experience.agent_sidebar.live_snapshot.agents;
      for (const id of [other, hidden, stale]) {
        agents.push({ ...agents[0], identity: id, member_id: id, agent_id: id, label: id });
      }
      return experience;
    };
    const reads: string[] = [];
    const early: string[] = [];
    connection.queryTimeline = async input => {
      if (input.identity) {
        reads.push(input.identity);
        if (!screen.queryByTestId(`chat-pane:${identity}`)) early.push(input.identity);
      }
      return { frames: [], available: true };
    };
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(screen.getByTestId(`chat-pane:${identity}`)).toBeInTheDocument();
    expect(early).toEqual([focus === "chat" ? other : identity]);
    expect(reads).toEqual(focus === "chat" ? [other, identity, hidden] : [identity, hidden]);
    expect(reads).not.toContain(stale);
  });

  function savedChats(hidden: string[]) {
    const connection = transport();
    const ids = [...hidden, identity];
    const load = connection.loadExperience;
    connection.loadExperience = async (...args) => {
      const experience = await load(...args);
      const agents = experience.agent_sidebar.live_snapshot.agents;
      for (const id of hidden) agents.push({ ...agents[0], identity: id, member_id: id, agent_id: id, label: id });
      return experience;
    };
    window.localStorage.setItem(`meta-console-dock-state:${namespace}`, JSON.stringify({
      tabs: ids.map(id => ({ id, presetId: "single", layout: { kind: "panel", panelId: id } })),
      panels: ids.map(id => ({
        id, mode: "console", target: { id, kind: "agent-chat", memberId: id, identity: id, title: id },
      })),
      activeTabId: identity, focusedPanelId: identity,
    }));
    const reads: string[] = [];
    let release!: () => void;
    const pending = new Promise<void>(resolve => { release = resolve; });
    connection.queryTimeline = async input => {
      if (input.identity) {
        reads.push(input.identity);
        await pending;
      }
      return { frames: [], available: true };
    };
    return { connection, reads, release };
  }

  it("starts a newly selected chat immediately and still restores every saved history once", async () => {
    const hidden = Array.from({ length: 30 }, (_, i) => `identity:other-${i}`);
    const { connection, reads, release } = savedChats(hidden);
    const selected = hidden[hidden.length - 1];
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(reads).toEqual([identity, hidden[0], hidden[1]]);
    await act(async () => { fireEvent.click(screen.getByTestId(`wstab:${selected}`).querySelector("button")!); });
    expect(screen.getByTestId(`chat-pane:${selected}`)).toBeInTheDocument();
    expect(reads).toEqual([identity, hidden[0], hidden[1], selected]);
    await act(async () => { release(); });
    expect(reads.sort()).toEqual([identity, ...hidden].sort());
  });

  it("starts both missing histories before the selected split mounts, joining any pending reads", async () => {
    const hidden = ["identity:a", "identity:b", "identity:c", "identity:d"];
    const { connection, reads, release } = savedChats(hidden);
    const [first, second, selected, beside] = hidden;
    const key = `meta-console-dock-state:${namespace}`;
    const saved = JSON.parse(window.localStorage.getItem(key)!);
    saved.tabs.splice(2, 2, {
      id: selected, presetId: "two_columns", layout: {
        kind: "split", id: "split", direction: "horizontal", ratio: 0.5,
        first: { kind: "panel", panelId: selected }, second: { kind: "panel", panelId: beside },
      },
    });
    window.localStorage.setItem(key, JSON.stringify(saved));
    const query = connection.queryTimeline;
    const early: string[] = [];
    connection.queryTimeline = input => {
      if (input.identity && input.automatic && !screen.queryByTestId(`chat-pane:${selected}`)) early.push(input.identity);
      return query(input);
    };
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(reads).toEqual([identity, first, second]);
    early.length = 0;
    const select = (id: string) => fireEvent.click(screen.getByTestId(`wstab:${id}`).querySelector("button")!);
    await act(async () => { select(selected); });
    expect(early).toEqual([selected, beside]);
    expect(screen.getByTestId(`chat-pane:${beside}`)).toBeInTheDocument();
    await act(async () => { select(first); });
    await act(async () => { select(selected); });
    await act(async () => { release(); });
    expect(reads).toEqual([identity, ...hidden]);
  });

  it.each([false, true])("checks only changed transcripts for cards when WorkGraph availability is %s", async available => {
    const next = "identity:other";
    const { connection, release } = savedChats([next]);
    const load = connection.loadExperience;
    connection.loadExperience = async () => ({ ...await load(), workgraph: { available } });
    const scan = vi.spyOn(adapters, "framesContainWorkGraphCards");
    let live!: Parameters<MetaConsoleTransport["subscribeTimeline"]>[1];
    connection.subscribeTimeline = (_input, onFrame) => {
      live = onFrame;
      return () => {};
    };
    release();
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(scan).toHaveBeenCalledTimes(available ? 2 : 0);
    scan.mockClear();
    await act(async () => { fireEvent.click(screen.getByTestId(`wstab:${next}`).querySelector("button")!); });
    expect(scan).not.toHaveBeenCalled();
    await act(async () => {
      live({ id: "new", identity, event: "text_delta", interactionId: "turn", data: "New text", timestampMs: 1 });
    });
    await act(async () => { fireEvent.click(screen.getByTestId(`wstab:${identity}`).querySelector("button")!); });
    expect(scan).toHaveBeenCalledTimes(available ? 1 : 0);
  });

  it.each([false, true])("reuses the saved page key only for unchanged hidden replays (correction %s)", async corrected => {
    const other = "identity:other";
    const { connection } = savedChats([other]);
    let live!: Parameters<MetaConsoleTransport["subscribeTimeline"]>[1];
    connection.subscribeTimeline = (_input, onFrame) => {
      live = onFrame;
      return () => {};
    };
    const measurements = vi.spyOn(turnWindow, "recentlyMeasured");
    const derive = vi.spyOn(adapters, "deriveTimelineEntries");
    let reads = 0;
    connection.queryTimeline = async input => {
      if (input.identity !== identity) return { frames: [], available: true };
      reads++;
      const frames = Array.from({ length: 64 }, (_, i) => {
        const frame = {
          id: "send-" + i, timestampMs: 100 + i, event: "user_input", sourceKind: "send", status: "delivered",
          identity, frameVersion: 2, data: { origin: "console", handling_mode: "queue", content: corrected && reads === 2 && i === 63 ? "Edited" : "Prompt " + i },
        };
        return [frame, { id: "update-" + i, event: "frame_updated", identity, data: { frame } }];
      }).flat();
      return { frames: [...frames, { id: "end", event: "turn_completed", identity, timestampMs: 200, data: {} }], available: true };
    };
    const select = (id: string) => fireEvent.click(screen.getByTestId(`wstab:${id}`).querySelector("button")!);
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(measurements).toHaveBeenCalled();
    const [page, scope] = measurements.mock.calls.at(-1)!;
    await act(async () => { select(other); });
    expect(screen.queryByTestId(`chat-pane:${identity}`)).toBeNull();
    derive.mockClear();
    measurements.mockClear();
    await act(async () => { live({ id: "gap", event: "replay_unavailable", data: {} }); });
    expect(reads).toBe(2);
    await act(async () => { select(identity); });
    expect(derive.mock.calls.some(([, frames]) => frames.length === 65)).toBe(true);
    const [reopened, key] = measurements.mock.calls.at(-1)!;
    expect(key).toBe(scope);
    if (corrected) {
      expect(reopened).not.toBe(page);
      expect(screen.getByTestId(`chat-pane:${identity}`)).toHaveTextContent("Edited");
    } else expect(reopened).toBe(page);
  });

  it("repairs a replay gap for a queued tab and reuses the recovered history", async () => {
    const queued = "identity:c";
    const { connection, reads, release } = savedChats(["identity:a", "identity:b", queued]);
    let live!: Parameters<MetaConsoleTransport["subscribeTimeline"]>[1];
    connection.subscribeTimeline = (_input, onFrame) => {
      live = onFrame;
      return () => {};
    };
    await act(async () => { render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />); });
    expect(reads).not.toContain(queued);
    await act(async () => { live({ id: "gap", event: "replay_unavailable", data: {} }); });
    expect(reads).toContain(queued);
    await act(async () => { release(); });
    expect(reads.filter(id => id === queued)).toHaveLength(1);
  });

  it("leaves queued reads behind when the workspace closes", async () => {
    const hidden = ["identity:a", "identity:b", "identity:c"];
    const { connection, reads, release } = savedChats(hidden);
    const view = render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={connection} />);
    await screen.findByTestId(`chat-pane:${identity}`);
    view.unmount();
    await act(async () => { release(); });
    expect(reads).toEqual([identity, hidden[0], hidden[1]]);
  });

  it("restores a saved layout as it was", async () => {
    window.localStorage.setItem(`meta-console-dock-state:${namespace}`, JSON.stringify({
      tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-1" } }],
      panels: [{ id: "panel-1", mode: "console", target: { id: "roster", kind: "roster", title: "Roster" } }],
      activeTabId: "tab-1", focusedPanelId: "panel-1",
    }));
    render(<ConsoleApp baseUrl="" storageNamespace={namespace} transport={transport()} />);
    await screen.findByTestId("roster-panel");
    expect(screen.queryByTestId("timeline-panel")).toBeNull();
  });
});
