import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ConsoleAgent } from "../../types";
import { useHistoryBackfill } from "./use-history-backfill";

// The day's history is loaded once per agent. A load answers whether the
// agent's history was read: the console makes no read on its own for an
// agent whose mob is listed as not loaded, and such an agent is not counted
// as loaded. Its history is read when the roster next changes and the mob
// is loaded, with no act of a person.

afterEach(cleanup);

const agent = (identity: string, state: string): ConsoleAgent => ({ identity, member_id: identity, state } as unknown as ConsoleAgent);

describe("the day's history of an agent whose mob is not loaded", () => {
  it("loads an explicitly located worker outside the initial batch only once and keeps the automatic limit", async () => {
    const agents = Array.from({ length: 520 }, (_, i) => agent(`agent-${i}`, "running"));
    const read: string[] = [];
    const loadHistory = async (identity: string) => { read.push(identity); };
    const hook = renderHook((selected: string) => useHistoryBackfill(agents, loadHistory, undefined, selected), { initialProps: "" });
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    expect(read.length).toBe(24);
    hook.rerender("agent-519");
    await waitFor(() => expect(read.slice(24)).toEqual(["agent-519"]));
    hook.rerender("agent-5");
    hook.rerender("agent-519");
    hook.rerender("outside-the-roster");
    expect(read.length).toBe(25);
  });

  it("is read once the mob is loaded and the roster changes, without a person's act", async () => {
    // What the mob of `support/reviewer` is, and which reads were made.
    let mobLoaded = false;
    const asked: string[] = [];
    const read: string[] = [];
    const loadHistory = async (identity: string): Promise<boolean> => {
      asked.push(identity);
      // Held back for an agent whose mob is not loaded: nothing is read.
      if (identity === "support/reviewer" && !mobLoaded) return false;
      read.push(identity);
      return true;
    };
    const hook = renderHook(
      (props: { agents: ConsoleAgent[] }) => useHistoryBackfill(props.agents, loadHistory),
      { initialProps: { agents: [agent("planner", "running"), agent("support/reviewer", "running")] } },
    );
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    expect(read).toEqual(["planner"]);
    expect(asked.sort()).toEqual(["planner", "support/reviewer"]);

    // The mob loads, and the roster is read again: the same two agents.
    mobLoaded = true;
    hook.rerender({ agents: [agent("planner", "running"), agent("support/reviewer", "running")] });
    await waitFor(() => expect(read).toEqual(["planner", "support/reviewer"]));
    // An agent whose history was read is not read again by a change of the roster.
    hook.rerender({ agents: [agent("planner", "idle"), agent("support/reviewer", "idle")] });
    await waitFor(() => expect(hook.result.current.loading).toBe(false));
    expect(read).toEqual(["planner", "support/reviewer"]);
  });

  it("is read once the set of loaded mobs changes, also when the roster did not change", async () => {
    // The page keeps its roster when no row of it differs: a mob can load
    // with every listed row as it was. The loader is then told by the value
    // that changes with the set of loaded mobs.
    let mobLoaded = false;
    const read: string[] = [];
    const loadHistory = async (identity: string): Promise<boolean> => {
      if (identity === "support/reviewer" && !mobLoaded) return false;
      read.push(identity);
      return true;
    };
    const agents = [agent("planner", "running"), agent("support/reviewer", "running")];
    const hook = renderHook(
      (props: { loadedMobs: string }) => useHistoryBackfill(agents, loadHistory, props.loadedMobs),
      { initialProps: { loadedMobs: "support>support!" } },
    );
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    expect(read).toEqual(["planner"]);

    // The mob loads; the roster is the same array.
    mobLoaded = true;
    hook.rerender({ loadedMobs: "support>support" });
    await waitFor(() => expect(read).toEqual(["planner", "support/reviewer"]));
    // A later change of the loaded mobs reads nobody again.
    hook.rerender({ loadedMobs: "support>support|archive>archive" });
    await waitFor(() => expect(hook.result.current.loading).toBe(false));
    expect(read).toEqual(["planner", "support/reviewer"]);
  });

  it("remembers a failed request without retrying it on every roster update", async () => {
    const asked: string[] = [];
    const loadHistory = async (identity: string): Promise<boolean> => {
      asked.push(identity);
      if (identity === "support/reviewer") throw new Error("the gateway refused the read");
      return true;
    };
    const hook = renderHook(
      (props: { agents: ConsoleAgent[]; loadedMobs: string }) => useHistoryBackfill(props.agents, loadHistory, props.loadedMobs),
      { initialProps: { agents: [agent("planner", "running"), agent("support/reviewer", "running")], loadedMobs: "a" } },
    );
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    hook.rerender({ agents: [agent("planner", "idle"), agent("support/reviewer", "idle")], loadedMobs: "b" });
    await waitFor(() => expect(hook.result.current.loading).toBe(false));
    expect(asked.sort()).toEqual(["planner", "support/reviewer"]);
  });
});

describe("shared recent history", () => {
  it("shares four requests across panes, boosts a selection and reads one more batch on demand", async () => {
    const agents = Array.from({ length: 520 }, (_, i) => agent(`agent-${i}`, "running"));
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const read: string[] = [];
    let active = 0, peak = 0;
    const load = async (id: string) => {
      read.push(id);
      peak = Math.max(peak, ++active);
      await gate;
      active--;
    };
    const today = renderHook(() => useHistoryBackfill(agents, load));
    const logs = renderHook(() => useHistoryBackfill(agents, load, undefined, "agent-519"));
    act(() => logs.result.current.refresh());
    expect(read).toEqual(["agent-0", "agent-1", "agent-2", "agent-3"]);
    expect(today.result.current.coverage?.pending).toBe(25);
    await act(async () => { release(); });
    expect(read[4]).toBe("agent-519");
    expect(read).toHaveLength(25);
    expect(logs.result.current.coverage?.read).toBe(25);
    await act(async () => {
      logs.result.current.coverage?.loadMore();
      today.result.current.coverage?.loadMore();
    });
    expect(today.result.current.coverage?.read).toBe(49);
    expect(logs.result.current.coverage?.remaining).toBe(471);
    expect(read).toHaveLength(49);
    expect(new Set(read).size).toBe(49);
    expect(peak).toBe(4);
  });

  it("reports failed, unavailable and limited reads separately and retries just the failed request", async () => {
    const agents = ["one", "two", "three", "four", "_system", "two"].map(key => agent(key, "running"));
    const read: string[] = [];
    const load = async (key: string) => {
      read.push(key);
      if (key === "one" && read.length === 1) throw new Error("offline");
      if (key === "two") return "unavailable" as const;
      if (key === "three") return "limited" as const;
    };
    const hook = renderHook(() => useHistoryBackfill(agents, load));
    await waitFor(() => expect(hook.result.current.loaded).toBe(true));
    expect(hook.result.current.coverage).toMatchObject({
      total: 4, read: 2, limited: 1, unavailable: 1, failed: 1, pending: 0,
    });
    await act(async () => hook.result.current.coverage?.retryFailed());
    expect(read).toEqual(["one", "two", "three", "four", "one"]);
    expect(hook.result.current.coverage).toMatchObject({ read: 3, failed: 0 });
  });

  it("rechecks a held agent in a later batch when its mob loads", async () => {
    const agents = Array.from({ length: 28 }, (_, i) => agent(String(i), "running"));
    const read: string[] = [];
    let held = true;
    const load = async (key: string) => {
      read.push(key);
      return key !== "26" || !held;
    };
    const hook = renderHook((mobs: string) => useHistoryBackfill(agents, load, mobs), { initialProps: "a" });
    await waitFor(() => expect(hook.result.current.coverage?.next).toBe(4));
    await act(async () => hook.result.current.coverage?.loadMore());
    expect(hook.result.current.coverage).toMatchObject({ held: 1, read: 27 });
    held = false;
    hook.rerender("a|b");
    await waitFor(() => expect(hook.result.current.coverage?.read).toBe(28));
    expect(read.slice(28)).toEqual(["26"]);
  });
});
