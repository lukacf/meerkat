import React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SearchPicker } from "./search-picker";

const choices = [
  { key: "other", label: "QA", search: "qa search team" },
  { key: "research", label: "Research" },
  { key: "search-21", label: "Search 21" },
  { key: "infra", label: "Site search" },
  { key: "search-1", label: "Search 1" },
  { key: "search", label: "Search" },
  { key: "agent-21", label: "Operations", search: "operations agent-21" },
  { key: "agent-2", label: "Help", search: "help agent-2" },
];

function open(list = choices) {
  const onChange = vi.fn();
  render(
    <SearchPicker noun="agent" label="Choose an agent" caption="Agent" choices={() => list}
      className="picker" testId="trigger" value="" onChange={onChange} />
  );
  fireEvent.click(screen.getByTestId("trigger"));
  const input = screen.getByRole("combobox", { name: "Search agents" });
  return {
    onChange, input,
    names: () => screen.queryAllByRole("option").map(option => option.textContent),
    search: (value: string) => fireEvent.change(input, { target: { value } }),
    key: (key: string) => fireEvent.keyDown(input, { key }),
  };
}

describe("Search picker", () => {
  it("prioritizes exact names for Enter, keeping ties in caller order and including metadata matches", () => {
    const { names, key, search, onChange } = open();
    search("  SEarch  ");
    expect(names()).toEqual(["Search", "Search 21", "Search 1", "Site search", "Research", "QA"]);
    search("   ");
    expect(names()).toEqual(choices.map(choice => choice.label));
    search("search");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("search");
    expect(screen.getByTestId("trigger")).toHaveFocus();
  });

  it("matches a whole identity before the same prefix on a different worker", () => {
    const { key, search, names, onChange } = open();
    search("Agent-2");
    expect(names()).toEqual(["Help", "Operations"]);
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("agent-2");
  });

  it("opens a matching phrase before a partial number or two scattered words", () => {
    const { key, search, onChange } = open([
      { key: "1", label: "Handoff 510 from Accounts" },
      { key: "2", label: "Transfer worker 51 sent Handoff 100" },
      { key: "3", label: "Transfer worker 12 sent Handoff 51" },
    ]);
    search("handoff 51");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("3");
  });

  it("keeps the active option mounted and follows a scroll before keyboard navigation", () => {
    const { key, input, onChange } = open(Array.from({ length: 520 }, (_, i) => ({
      key: String(i), label: "Worker " + i,
    })));
    const list = screen.getByRole("listbox");
    Object.defineProperties(list, {
      clientHeight: { value: 220 },
      clientWidth: { value: 300 },
      scrollHeight: { value: 520 * 44 },
    });
    const active = () => document.getElementById(input.getAttribute("aria-activedescendant")!);
    fireEvent.scroll(list, { target: { scrollTop: 427 * 44 - 12 } });
    expect(active()).toHaveTextContent("Worker 427");
    expect(screen.getAllByRole("option").length).toBeLessThan(24);
    key("ArrowDown");
    expect(active()).toHaveTextContent("Worker 428");
    expect(list.scrollTop).toBe(427 * 44 - 12);
    fireEvent.scroll(list, { target: { scrollTop: 4 * 44 + 10 } });
    expect(active()).toHaveTextContent("Worker 8");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("8");
  });

  it("puts complete words first even when the user omits part of a name", () => {
    const { key, search, names, onChange, input } = open(
      [519, 510, 51].map(id => ({ key: String(id), label: "Transfer worker " + id })),
    );
    search("not present");
    key("Enter");
    expect(onChange).not.toHaveBeenCalled();
    expect(input).not.toHaveAttribute("aria-activedescendant");
    search("transfer  51");
    expect(names()).toEqual(["Transfer worker 51", "Transfer worker 519", "Transfer worker 510"]);
    key("ArrowDown");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("519");
  });
});
