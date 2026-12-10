import { useRef } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { QuoteSelectionAction } from "./quote-selection-action";

function Harness() {
  const viewportRef = useRef<HTMLDivElement>(null);
  return (
    <>
      <div ref={viewportRef} data-testid="viewport">
        <div data-quote-message-id="m1">Quotable text of one message</div>
        <QuoteSelectionAction viewportRef={viewportRef} onQuote={() => {}} onError={() => {}} />
      </div>
      <textarea data-testid="composer" />
    </>
  );
}

/** A caret moving in a text field, as a browser announces it: at the field, bubbling to the document. */
function caretMoves(field: HTMLElement) {
  fireEvent(field, new Event("selectionchange", { bubbles: true }));
}

describe("the quote action and the document's selection", () => {
  afterEach(() => {
    window.getSelection()?.removeAllRanges();
    vi.restoreAllMocks();
  });

  // Reading the selection makes the browser lay the page out at once when a streamed token has just changed it. A
  // typed key moves the caret of the composer and selects nothing in the transcript: with no quote button shown
  // there is nothing to place or to take away, and the selection is not read.
  it("reads no selection for a caret that moves in a text field while no quote button is shown", () => {
    render(<Harness />);
    const read = vi.spyOn(window, "getSelection");
    caretMoves(screen.getByTestId("composer"));
    caretMoves(screen.getByTestId("composer"));
    expect(read).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Add to message" })).toBeNull();
  });

  // A shown button is still judged when a text field announces a change: a click into a field takes the selection
  // out of the transcript, and the field's own event is the only one a browser fires for it. Once the button is
  // gone the next key reads nothing again.
  it("judges a shown quote button when a text field announces a change, and stops once it is gone", () => {
    render(<Harness />);
    const composer = screen.getByTestId("composer");
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.selectNodeContents(screen.getByText("Quotable text of one message").firstChild!);
    selection.removeAllRanges();
    selection.addRange(range);
    // Counted from here on: only the reads the quote action makes.
    const read = vi.spyOn(window, "getSelection");
    fireEvent(document, new Event("selectionchange"));
    expect(read).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Add to message" })).toBeTruthy();

    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("button", { name: "Add to message" })).toBeTruthy();

    selection.removeAllRanges();
    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(3);
    expect(screen.queryByRole("button", { name: "Add to message" })).toBeNull();

    caretMoves(composer);
    expect(read).toHaveBeenCalledTimes(3);
  });
});
