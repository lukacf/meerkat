// The titles of work items that the Work orders panel reads for itself.
//
// An order about a work item is named by the item's title. The app titles
// an item from its own WorkGraph read first (lib/work-orders-door.ts,
// `workOrderItemTitles`). That read does not hold every item an order can
// be about: not a finished item, and no item of a hosted team. For such an
// order the panel asks the gateway for that one item by its id
// (`meta/workgraph/get`), and what the gateway answered is kept here for
// the session of the page, so that a panel that is closed and opened again
// asks for no item twice. Items are read one by one, for the orders on
// screen: the finished items are never read as a set.
//
// One store is for one signed-in caller and one team: whether an item may
// be read is the gateway's answer to that caller at that team's door.

/** Reads the title of one work item by its id. Resolves with the title, or
 * with null where the gateway answered and gave none (the item has no
 * title, or the caller may not read it). Rejects where no answer came. */
export type WorkOrderItemTitleRead = (itemId: string) => Promise<string | null>;

/** How many items are read at once. An operator's list can hold a hundred
 * orders about finished items; they are asked for a few at a time. */
export const ITEM_TITLE_READS_AT_ONCE = 4;

/** The titles a panel read for itself, by item id. */
export interface WorkOrderItemTitles {
  /** What was read of the item's title: the title; null where the gateway
   * answered and gave none; undefined where no answer is kept (the item
   * was not asked for, is being read, or its last read got no answer). */
  titleOf(itemId: string): string | null | undefined;
  /** Ask for the titles of `itemIds`, each once: an item whose answer is
   * kept, or that is being read, is not asked for again. A read that got
   * no answer keeps nothing, so a later call asks for that item again. */
  read(itemIds: readonly string[], readTitle: WorkOrderItemTitleRead): void;
  /** Call `listener` after every read that ended. Returns what ends it. */
  subscribe(listener: () => void): () => void;
  /** A number that changes with every read that ended. */
  version(): number;
}

/** A store of the titles read in one session of the page. */
export function createWorkOrderItemTitles(): WorkOrderItemTitles {
  const kept = new Map<string, string | null>();
  // Asked for and not answered yet: waiting, or being read.
  const asked = new Set<string>();
  const waiting: Array<{ itemId: string; readTitle: WorkOrderItemTitleRead }> = [];
  const listeners = new Set<() => void>();
  let reading = 0;
  let version = 0;

  const ended = (itemId: string) => {
    asked.delete(itemId);
    reading -= 1;
    version += 1;
    for (const listener of [...listeners]) listener();
    next();
  };
  const next = () => {
    while (reading < ITEM_TITLE_READS_AT_ONCE && waiting.length > 0) {
      const { itemId, readTitle } = waiting.shift()!;
      reading += 1;
      let answer: Promise<string | null>;
      try {
        answer = Promise.resolve(readTitle(itemId));
      } catch (error) {
        answer = Promise.reject(error);
      }
      answer.then(
        (title) => {
          const text = typeof title === "string" ? title.trim() : "";
          kept.set(itemId, text || null);
          ended(itemId);
        },
        // No answer: nothing is known of the item, and it may be asked for again.
        () => ended(itemId),
      );
    }
  };

  return {
    titleOf: (itemId) => kept.get(itemId),
    read: (itemIds, readTitle) => {
      for (const itemId of itemIds) {
        if (!itemId || kept.has(itemId) || asked.has(itemId)) continue;
        asked.add(itemId);
        waiting.push({ itemId, readTitle });
      }
      next();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    version: () => version,
  };
}

/** The title in the gateway's answer to the read of one work item
 * (`{ item: { title } }`): its text, trimmed, or null where the answer
 * holds none. */
export function workOrderItemTitleIn(answer: unknown): string | null {
  const item = (answer as { item?: unknown } | null | undefined)?.item;
  const title = (item as { title?: unknown } | null | undefined)?.title;
  return typeof title === "string" && title.trim() ? title.trim() : null;
}

/** The ids of the work items that `orders` are about and that `titled`
 * has no title for, each once, in the order of the orders. */
export function workOrderItemsWithoutTitle(
  orders: ReadonlyArray<{ subject: { kind: string; itemId?: string } }>,
  titled: (itemId: string) => string | undefined,
): string[] {
  const ids: string[] = [];
  for (const { subject } of orders) {
    const itemId = subject.kind === "item" ? subject.itemId : undefined;
    if (itemId && titled(itemId) === undefined && !ids.includes(itemId)) ids.push(itemId);
  }
  return ids;
}
