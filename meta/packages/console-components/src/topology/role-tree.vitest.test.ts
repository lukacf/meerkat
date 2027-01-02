import { expect, test } from "vitest";

import { buildGraph } from "./data";
import { topologyRoles } from "./role-tree";

test("role counts follow the visible, sorted members of each status snapshot", () => {
  const graph = buildGraph(["z", "a", "b", "retired", "outside"].map(identity => ({
    identity, label: identity, role: identity === "b" ? "lead" : "worker", wired_to: [], labels: {},
  })), []);
  const find = (id: string) => graph.byId.get(id)!;
  find("outside").kind = "external";
  const status = new Map([
    [find("a").id, { working: true }],
    [find("outside").id, { working: true }],
    [find("retired").id, { working: true, retired: true }],
  ]);
  const before = topologyRoles(graph, status);
  expect(before.count).toBe(3);
  expect(before.rootWorking).toBe(1);
  expect(before.grouped).toEqual([
    ["lead", [find("b")], 0],
    ["worker", [find("a"), find("z")], 1],
  ]);
  const after = topologyRoles(graph, new Map(status).set(find("b").id, { working: true }));
  expect(after.rootWorking).toBe(2);
  expect(after.grouped[0]?.[2]).toBe(1);
  expect(before.grouped[0]?.[2]).toBe(0);
});
