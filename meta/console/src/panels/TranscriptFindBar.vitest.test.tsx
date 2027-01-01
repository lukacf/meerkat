import React from "react";
import { act, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TranscriptFindBar } from "./TranscriptFindBar";

afterEach(() => vi.useRealTimers());

it.each([
  // A previous visit scrolled the result past the match, or the match
  // starts below its scroll box. The browser clamps at either end.
  { line: 10, start: 900, expected: 0 },
  { line: 950, start: 0, expected: 860 },
  { line: 2190, start: 0, expected: 2000 },
  { line: 100, start: 50, expected: 50 },
])("reveals a tool match at $line before positioning the transcript", ({ line, start, expected }) => {
  vi.useFakeTimers();
  const bodyRef = React.createRef<HTMLDivElement>();
  const jump = vi.fn();
  const view = render(<>
    <TranscriptFindBar query="needle" onChange={() => {}} find={() => ["row"]} bodyRef={bodyRef} onJump={jump} />
    <div ref={bodyRef}>
      <div data-conversation-row-id="row"><pre className="cc-tool-call__pre">needle</pre></div>
    </div>
  </>);
  const body = bodyRef.current!;
  const row = body.firstElementChild!;
  const tool = view.getByText("needle");
  body.getBoundingClientRect = () => new DOMRect(0, 0, 400, 500);
  row.getBoundingClientRect = () => new DOMRect(0, 24, 400, 1024);
  tool.getBoundingClientRect = () => new DOMRect(0, 824, 400, 200);
  let inner = start;
  Object.defineProperties(tool, {
    clientHeight: { value: 200 },
    scrollHeight: { value: 2200 },
    scrollTop: { get: () => inner, set: (y: number) => { inner = Math.max(0, Math.min(2000, y)); } },
  });
  vi.spyOn(document, "createRange").mockImplementation(() => {
    const range = new Range();
    range.getBoundingClientRect = () => new DOMRect(0, 824 + line - inner, 42, 20);
    return range;
  });
  act(() => { vi.advanceTimersToNextFrame(); });
  expect(tool.scrollTop).toBe(expected);
  // Outer centre minus the actual, clamped match offset within the row.
  expect(jump).toHaveBeenLastCalledWith("row", 240 - (800 + line - expected));
});
