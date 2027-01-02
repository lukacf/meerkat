import { renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { z } from "zod";
import { decisionLedgerOffer, useDecisionLedger } from "./decision-ledger";
import { filesClient } from "./files";
import { ensureAbortSignalAny } from "./fixtures/two-root-gateway";

// Count construction while keeping the real response validators.
vi.mock("zod", async importOriginal => {
  const original = await importOriginal<typeof import("zod")>();
  return { ...original, z: { ...original.z, object: vi.fn(original.z.object) } };
});

const eagerSchemas = vi.mocked(z.object).mock.calls.length;

it("builds Files and Ledger validators once on first use and rejects malformed first responses", async () => {
  expect(eagerSchemas).toBe(0);
  decisionLedgerOffer();
  expect(z.object).not.toHaveBeenCalled();
  const scope = {
    callerScope: "one", callerForRequest: async () => "one", baseUrl: "", reportFailure: vi.fn(),
  };
  const client = filesClient(scope);
  const fileCount = vi.mocked(z.object).mock.calls.length;
  expect(fileCount).toBeGreaterThan(0);
  filesClient({ ...scope, callerScope: "two" });
  expect(z.object).toHaveBeenCalledTimes(fileCount);
  const restore = ensureAbortSignalAny();
  vi.stubGlobal("fetch", async () => Response.json({ files: [{}] }));
  try {
    await expect(client.list(undefined, new AbortController().signal)).rejects.toBeInstanceOf(z.ZodError);
  } finally {
    vi.unstubAllGlobals();
    restore();
  }

  const mount = () => renderHook(() => useDecisionLedger({
    canManage: true, teamName: "Ops", offer: { ...decisionLedgerOffer(), list: true, create: true },
    run: async () => ({ can_create: true, decisions: [{}] }),
  }));
  const first = mount();
  await waitFor(() => expect(first.result.current.error).toBeTruthy());
  expect(first.result.current.rows).toEqual([]);
  expect(first.result.current.canCreate).toBe(false);
  first.unmount();
  const total = vi.mocked(z.object).mock.calls.length;
  expect(total).toBeGreaterThan(fileCount);
  const second = mount();
  await waitFor(() => expect(second.result.current.error).toBeTruthy());
  second.unmount();
  expect(z.object).toHaveBeenCalledTimes(total);
});
