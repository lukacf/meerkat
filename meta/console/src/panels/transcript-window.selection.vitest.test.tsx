import * as React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useTurnWindow } from "./transcript-window";

class QuietResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

const TURNS = [{ id: "t0" }, { id: "t1" }, { id: "t2" }];
const renderKey = (turn: { id: string }) => turn.id;

function Harness() {
  const bodyRef = React.useRef<HTMLDivElement>(null);
  useTurnWindow(bodyRef, TURNS, true, renderKey);
  return (
    <>
      <div ref={bodyRef} data-testid="body">
        {TURNS.map((turn) => (
          <div key={turn.id} data-conversation-turn-id={turn.id}>
            <p>{`The text of turn ${turn.id}`}</p>
            {/* A text field of a turn's own, as a question's reply field is. */}
            {turn.id === "t2" ? <textarea data-testid="reply" /> : null}
          </div>
        ))}
      </div>
      <textarea data-testid="composer" />
    </>
  );
}

/** A caret moving in a text field, as a browser announces it: at the field, bubbling to the document. */
function caretMoves(field: HTMLElement) {
  fireEvent(field, new Event("selectionchange", { bubbles: true }));
}

describe("the turn window and the document's selection", () => {
  beforeEach(() => { vi.stubGlobal("ResizeObserver", QuietResizeObserver); });
  afterEach(() => {
    window.getSelection()?.removeAllRanges();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  // Reading the selection makes the browser lay the page out at once when a streamed token has just changed it. A
  // typed key moves the caret of the composer and selects nothing in the transcript: with no selection pinned there
  // is nothing to compare, and the selection is not read.
  it("reads no selection for a caret that moves in a text field while no selection is pinned", () => {
    render(<Harness />);
    const read = vi.spyOn(document, "getSelection");
    caretMoves(screen.getByTestId("composer"));
    caretMoves(screen.getByTestId("composer"));
    expect(read).not.toHaveBeenCalled();
    // A text field inside a turn is a text field as well: its caret selects none of the transcript's text.
    caretMoves(screen.getByTestId("reply"));
    expect(read).not.toHaveBeenCalled();
    // A change of the document's own selection is read as before.
    fireEvent(document, new Event("selectionchange"));
    expect(read).toHaveBeenCalledTimes(1);
  });

  // A pinned selection is still compared when a text field announces a change: a click into a field moves the
  // selection out of the transcript, and the field's own event is the only one a browser fires for it. Once the
  // pin is released the next key reads nothing again.
  it("compares a pinned selection when a text field announces a change, and stops once it is released", () => {
    render(<Harness />);
    const composer = screen.getByTestId("composer");
    const text = screen.getByText("The text of turn t1").firstChild!;
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.selectNodeContents(text);
    selection.removeAllRanges();
    selection.addRange(range);
    // Counted from here on: only the reads the turn window makes.
    const read = vi.spyOn(document, "getSelection");
    fireEvent(document, new Event("selectionchange"));
    expect(read).toHaveBeenCalledTimes(1);

    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(2);

    selection.removeAllRanges();
    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(3);

    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(3);
  });
});
