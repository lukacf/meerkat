import { describe, expect, it } from "vitest";

import { selectionChangeIsInTextField } from "./selection-change";

/** An event as a listener on the document receives it after it was dispatched at `target`. */
function dispatchedAt(target: EventTarget): Event {
  let seen: Event | undefined;
  const listener = (event: Event) => { seen = event; };
  document.addEventListener("selectionchange", listener);
  try {
    target.dispatchEvent(new Event("selectionchange", { bubbles: true }));
  } finally {
    document.removeEventListener("selectionchange", listener);
  }
  return seen!;
}

function mounted<T extends HTMLElement>(element: T): T {
  document.body.appendChild(element);
  return element;
}

describe("selectionChangeIsInTextField", () => {
  // The table of what counts as a text field's own selection change. A wider answer would leave a
  // selection in the page unread; a narrower one would read the selection on every typed key again.
  it.each([
    ["a textarea", () => mounted(document.createElement("textarea")), true],
    ["an input", () => mounted(document.createElement("input")), true],
    ["the document", () => document, false],
    ["an element that is no text field", () => mounted(document.createElement("div")), false],
    ["an editable element that is no text field", () => {
      const element = mounted(document.createElement("div"));
      element.setAttribute("contenteditable", "true");
      return element;
    }, false],
  ] as const)("says of an event fired at %s: %s", (_name, target, expected) => {
    const at = target();
    try {
      expect(selectionChangeIsInTextField(dispatchedAt(at))).toBe(expected);
    } finally {
      if (at instanceof HTMLElement) at.remove();
    }
  });

  it("says no where there is no event or no target to judge", () => {
    expect(selectionChangeIsInTextField(undefined)).toBe(false);
    expect(selectionChangeIsInTextField(new Event("selectionchange"))).toBe(false);
  });
});
