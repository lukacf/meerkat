import * as React from "react";
import { agentDisplayName, useAgentDirectory } from "../panel-kit";
import { useRecordPages } from "../panel-kit/record-pages";

interface PendingCard {
  pendingId: string;
  origin: { identity: string };
}

interface Place { slot?: number }

/** A confirmed reply replaces the focused card. Only take lost focus on
 * arrival, never on a later update or from another control. */
export function useReceiptFocus(closedAtMs: number) {
  const line = React.useRef<HTMLElement | null>(null);
  React.useEffect(() => {
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (Date.now() - closedAtMs < 5_000 && (active === null || active === document.body)) {
      line.current?.focus({ preventScroll: true });
    }
  }, []);
  return line;
}

/** Remember focus without rerendering a queue for each tab stop. A
 * click on the pager or search field is an explicit choice to move on. */
export function usePendingFocus() {
  const focus = React.useRef<string | null>(null);
  const moving = (event: React.SyntheticEvent<HTMLElement>) => {
    if ((event.target as Element).closest(".record-pages__filters")) focus.current = null;
  };
  const events = {
    onFocusCapture: (event: React.FocusEvent<HTMLElement>) => {
      focus.current = event.target.closest<HTMLElement>("[data-inbox-card]")?.dataset.inboxCard ?? null;
    },
    onBlurCapture: () => { focus.current = null; },
    onClickCapture: moving,
    onChangeCapture: moving,
  };
  return { focus, events };
}

/** Shared by the inbox and the corresponding cards in a conversation.
 * Only a card the user could have seen gets a departure notice. A refresh
 * that shifts an answer across a page boundary keeps its input mounted. */
export function usePendingPages<T extends Place, C extends PendingCard>(
  entries: readonly T[],
  notices: readonly { slot: number }[] | undefined,
  card: (entry: T) => C,
  describe: (card: C) => string,
  options: { size: number; label: string; testId: string },
) {
  const directory = useAgentDirectory();
  const text = React.useCallback((entry: T) => {
    const item = card(entry);
    return [item.pendingId, item.origin.identity, agentDisplayName(item.origin.identity, directory), describe(item)].join(" ");
  }, [directory, describe, card]);
  const { focus, events } = usePendingFocus();
  const page = useRecordPages(entries, text, {
    ...options,
    keepVisible: focus.current ? entry => card(entry).pendingId === focus.current : undefined,
  });
  const container = { ref: page.section, ...events };
  const seen = React.useRef(new Set<number>());
  React.useEffect(() => {
    const visible = new Set(page.visible);
    const places = new Set<number>();
    for (const entry of entries) {
      if (entry.slot !== undefined && (visible.has(entry) || seen.current.has(entry.slot))) places.add(entry.slot);
    }
    for (const { slot } of notices ?? []) if (seen.current.has(slot)) places.add(slot);
    seen.current = places;
  }, [page.visible, entries, notices]);
  return { ...page, container, shown: seen };
}
