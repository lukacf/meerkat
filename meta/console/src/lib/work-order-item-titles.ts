// What the Work orders panel reads for itself of the work items its orders
// are about: an item's title and its description.
//
// An order about a work item is named by the item's title. The app titles
// an item from its own WorkGraph read first (lib/work-orders-door.ts,
// `workOrderItemTitles`). That read does not hold every item an order can
// be about: no item at all in a page that never showed WorkGraph, no item
// of a hosted team, and no finished item unless a person shows finished
// items in WorkGraph. An order that was accepted
// is about an item, whatever it was offered about, so these are the orders
// a person inspects. For such an order the panel asks the gateway for that
// one item by its id (`meta/workgraph/get`), and what the gateway answered
// is kept here for the session of the page, so that a panel that is closed
// and opened again asks for no item twice. Items are read one by one, for
// the orders the panel lists: the items of a team are never read as a set.
//
// One store is for one signed-in caller and one team: whether an item may
// be read is the gateway's answer to that caller at that team's door.

/** What the gateway answered of one work item: its title and its
 * description, each null where the answer gave none. */
export interface WorkOrderItemWords {
  title: string | null;
  description: string | null;
}

/** Reads one work item by its id. Resolves with its words, or with null
 * where the gateway has no such item for this caller (the caller may not
 * read it, or the team has none of that id). Rejects where the read said
 * nothing of the item: no answer came, or one that is about something
 * else. */
export type WorkOrderItemRead = (itemId: string) => Promise<WorkOrderItemWords | null>;

/** How many items are read at once. An operator's list can hold a hundred
 * orders about items the app does not hold; they are asked for a few at a
 * time. */
export const ITEM_READS_AT_ONCE = 4;

/** What a panel read for itself of work items, by item id. */
export interface WorkOrderItemTitles {
  /** What was read of the item's title: the title; null where the gateway
   * answered and gave none; undefined where no answer is kept (the item
   * was not asked for, is being read, or its last read got no answer). */
  titleOf(itemId: string): string | null | undefined;
  /** What was read of the item's description, in the same three ways. */
  descriptionOf(itemId: string): string | null | undefined;
  /** Ask for `itemIds`, each once: an item whose answer is kept, or that
   * is being read, is not asked for again. A read that got no answer keeps
   * nothing, so a later call asks for that item again. */
  read(itemIds: readonly string[], readItem: WorkOrderItemRead): void;
  /** Forget everything that was read, and tell the listeners. What a
   * caller read under a right the gateway has since refused it is not
   * kept: the answer to a read that is under way is not kept either, and
   * every item is asked for again by the next read that names it. The
   * mark of an operator's reads goes too. */
  clear(): void;
  /** Say that the caller is listed every order of the team: from now on
   * the store can hold words that were read for orders of others. The
   * store outlives a panel, so the mark is the store's: a panel that is
   * built later finds what an earlier one read. */
  markOperator(): void;
  /** The caller is an operator no more (the gateway refused it the list
   * of every order for access, or the door says so). A store that holds
   * the mark forgets everything, as {@link clear} does, and the mark goes;
   * a store without it holds nothing an operator read, and keeps what it
   * holds. Returns whether it forgot. */
  dropOperator(): boolean;
  /** How many times the store was cleared. It changes with nothing else:
   * a panel reads its items again after a clearing, and not after a read
   * that merely ended. */
  clearings(): number;
  /** Call `listener` after every read that ended and after a clearing.
   * Returns what ends it. */
  subscribe(listener: () => void): () => void;
  /** A number that changes with every read that ended and with a
   * clearing. */
  version(): number;
}

const NOTHING_READABLE: WorkOrderItemWords = { title: null, description: null };

/** A store of what was read of work items in one session of the page. */
export function createWorkOrderItemTitles(): WorkOrderItemTitles {
  const kept = new Map<string, WorkOrderItemWords>();
  // Asked for and not answered yet: waiting, or being read.
  const asked = new Set<string>();
  const waiting: Array<{ itemId: string; readItem: WorkOrderItemRead }> = [];
  const listeners = new Set<() => void>();
  let reading = 0;
  let version = 0;
  // Counts the clearings: a read belongs to the time it was made in.
  let cleared = 0;
  // The caller was listed every order of the team since the last clearing.
  let operator = false;

  const tell = () => {
    version += 1;
    for (const listener of [...listeners]) listener();
  };
  const clear = () => {
    cleared += 1;
    operator = false;
    kept.clear();
    asked.clear();
    waiting.length = 0;
    tell();
  };
  const ended = (itemId: string, madeIn: number) => {
    // A read of before a clearing is asked for no more: its item may have been asked for anew.
    if (madeIn === cleared) asked.delete(itemId);
    reading -= 1;
    tell();
    next();
  };
  const next = () => {
    while (reading < ITEM_READS_AT_ONCE && waiting.length > 0) {
      const { itemId, readItem } = waiting.shift()!;
      const madeIn = cleared;
      reading += 1;
      let answer: Promise<WorkOrderItemWords | null>;
      try {
        answer = Promise.resolve(readItem(itemId));
      } catch (error) {
        answer = Promise.reject(error);
      }
      answer.then(
        (words) => {
          // An answer to a read that was made before a clearing is not kept.
          if (madeIn === cleared) {
            kept.set(itemId, words ? { title: textOrNull(words.title), description: textOrNull(words.description) } : NOTHING_READABLE);
          }
          ended(itemId, madeIn);
        },
        // No answer: nothing is known of the item, and it may be asked for again.
        () => ended(itemId, madeIn),
      );
    }
  };

  return {
    titleOf: (itemId) => kept.get(itemId)?.title,
    descriptionOf: (itemId) => kept.get(itemId)?.description,
    read: (itemIds, readItem) => {
      for (const itemId of itemIds) {
        if (!itemId || kept.has(itemId) || asked.has(itemId)) continue;
        asked.add(itemId);
        waiting.push({ itemId, readItem });
      }
      next();
    },
    clear,
    markOperator: () => { operator = true; },
    dropOperator: () => {
      if (!operator) return false;
      clear();
      return true;
    },
    clearings: () => cleared,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    version: () => version,
  };
}

function textOrNull(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

/** The words in the gateway's answer to the read of one work item
 * (`{ item: { title, description } }`): each text trimmed, or null where
 * the answer holds none. An answer that is no item gives neither. */
export function workOrderItemWordsIn(answer: unknown): WorkOrderItemWords {
  const item = (answer as { item?: unknown } | null | undefined)?.item as { title?: unknown; description?: unknown } | null | undefined;
  return { title: textOrNull(item?.title), description: textOrNull(item?.description) };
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
