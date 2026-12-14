import {
  buildWorkGraphModel,
  workGraphItemStatus,
  type WorkGraphModel,
  type WorkGraphModelInput,
} from "./workgraph-layout";

// Compare the actual wire values. An unchanged ledger sequence or item
// revision alone cannot prove the visible scope, evidence or owner is equal.
// Stop on a difference without allocating a second serialized snapshot.
function sameValue(a: unknown, b: unknown, depth = 0): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object" || depth > 32) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!sameValue(a[i], b[i], depth + 1)) return false;
    }
    return true;
  }
  if (Array.isArray(b)) return false;
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  for (const key of keys) {
    if (!Object.hasOwn(b, key) || !sameValue(
      (a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key], depth + 1,
    )) return false;
  }
  return true;
}

// A new capture time can change whether an open item waits on an unseen
// dependency. Without server readiness, the local clock also gates leases.
// Invalidate conservatively in either direction, even on clock rollback.
function crossedGate(input: WorkGraphModelInput, before: number, after: number): boolean {
  if (before === after) return false;
  const low = Math.min(before, after);
  const high = Math.max(before, after);
  const crossed = (value?: string) => {
    if (!value) return false;
    const at = Date.parse(value);
    return low < at && at <= high;
  };
  for (const item of input.items) {
    const status = workGraphItemStatus(item);
    if (status === "in_progress" && !input.readyItemIds) {
      if (crossed(item.claim?.lease_expires_at)) return true;
    } else if (status !== "open") continue;
    if (crossed(item.due_at) || crossed(item.not_before) || crossed(item.snoozed_until)) return true;
  }
  return false;
}

interface Projection {
  model: WorkGraphModel;
  items: WorkGraphModelInput["items"];
  edges: WorkGraphModelInput["edges"];
}

/** One immutable snapshot per pane. Freshness, counts, activity and access
 * notices live outside the projection and always come from the latest read. */
export function createWorkGraphProjection() {
  let previous: { input: WorkGraphModelInput; at: number; result: Projection } | undefined;
  return (input: WorkGraphModelInput): Projection => {
    const now = input.now ?? Date.now();
    const captured = input.readyItemIds && input.capturedAt ? Date.parse(input.capturedAt) : NaN;
    const at = Number.isFinite(captured) ? captured : now;
    if (previous) {
      const old = previous.input;
      if (old.items.length === input.items.length && old.edges.length === input.edges.length
        && old.finishedHeld === input.finishedHeld && old.liveComplete === input.liveComplete
        && old.truncated === input.truncated
        && sameValue(old.outsideSnapshotIds, input.outsideSnapshotIds)
        && sameValue(old.readyItemIds, input.readyItemIds) && sameValue(old.attention, input.attention)
        && sameValue(old.items, input.items) && sameValue(old.edges, input.edges)
        && !crossedGate(input, previous.at, at)) {
        return previous.result;
      }
    }
    const model = buildWorkGraphModel({ ...input, now });
    const result = { model, items: input.items, edges: input.edges };
    previous = { input, at, result };
    return result;
  };
}
