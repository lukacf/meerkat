// The finish-by target is not a member of the released `WorkItem`: it is read
// through the new `WorkItemView`. Code written against the released type
// keeps type-checking, the client's readers still answer `WorkItem`, and a
// view can be handed to anything that takes an item.
import type { MeerkatClient } from "../src/client.js";
import type { WorkItem, WorkItemView } from "../src/generated/types.js";
import { parseWorkItem, parseWorkItemView } from "../src/generated/types.js";

/** A consumer written against the last release: it knows `WorkItem` only. */
async function readsAsBefore(client: MeerkatClient): Promise<WorkItem> {
  const item: WorkItem = await client.getWorkGraphItem("work_1");
  const title: string = item.title;
  const due: string | null | undefined = item.due_at;
  void [title, due];
  return item;
}

/** The released item, written out member by member, is still a `WorkItem`. */
const released: WorkItem = {
  cancelled_child_join_policy: "require_success",
  completion_policy: { kind: "self_attest" },
  created_at: "2026-01-01T00:00:00Z",
  failed_child_join_policy: "require_success",
  id: "work_1",
  machine_state: {},
  namespace: "default",
  priority: "medium",
  realm_id: "realm",
  revision: 1,
  status: "open",
  title: "A title",
  updated_at: "2026-01-01T00:00:00Z",
};

// A view is the released item and, beside its members, the target.
const view: WorkItemView = { ...released, finish_by: "2030-01-02T03:04:05Z" };
const target: string | null | undefined = view.finish_by;
const withoutTarget: WorkItemView = released;
const asItem: WorkItem = view;
const parsedItem: WorkItem = parseWorkItem({});
const parsedView: WorkItemView = parseWorkItemView({});

// @ts-expect-error The released item has no finish_by member.
const notOnTheItem: string | undefined = released.finish_by;
// @ts-expect-error A target is a timestamp string, not a number.
const notANumber: WorkItemView = { ...released, finish_by: 7 };
void [
  readsAsBefore,
  target,
  withoutTarget,
  asItem,
  parsedItem,
  parsedView,
  notOnTheItem,
  notANumber,
];
