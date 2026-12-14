import { describe, expect, it } from "vitest";
import { transcriptMatchRanges, transcriptSearchText } from "./transcript-find";

function matches(markup: string, query: string) {
  const row = document.createElement("div");
  row.innerHTML = markup;
  return transcriptMatchRanges(row, query).map(range => range.toString());
}

describe("Find in transcript", () => {
  it("finds the visible phrase and keeps the original markup and link target searchable", () => {
    const source = "Read **the** `inline code` and [release notes](https://example.test/guide_(new)).";
    const text = transcriptSearchText(source);
    expect(text).toContain(source.toLowerCase());
    expect(text).toContain("read the inline code and release notes.");
    expect(transcriptSearchText("The _last_ ~~old~~ __stable__ item")).toContain("the last old stable item");
    expect(transcriptSearchText("Use retry_policy and _new_ values")).toContain("use retry_policy and new values");
  });

  it("highlights one phrase through emphasis, code and links, and advances to the next occurrence", () => {
    const p = '<p>Read <strong>the</strong> <code>inline code</code> and <a>release notes</a>.</p>';
    const match = "the inline code and release";
    expect(matches(p + p, match)).toEqual([match, match]);
    expect(matches("<p><em>to</em>day <strong>to</strong>day</p>", " today ")).toEqual(["today", "today"]);
    expect(matches("<p>Soft\nwrap</p>", "soft wrap")).toEqual(["Soft\nwrap"]);
  });

  it("avoids accidental matches between cells, paragraphs or hidden labels", () => {
    expect(matches("<table><tr><td>red</td><td>wood</td></tr></table><p>red</p><p>wood</p>", "redwood")).toEqual([]);
    expect(matches('<span hidden>yes</span><em aria-hidden="true">yes</em><p>YES</p>', "yes")).toEqual(["YES"]);
  });

  it("maps lowercased offsets back to the original UTF-16 text", () => {
    const markup = "<p>📍İstanbul <strong>İN</strong> 東京</p>";
    expect(matches(markup, "📍i")).toEqual(["📍İ"]);
    expect(matches(markup, "stanbul i")).toEqual(["stanbul İ"]);
    expect(matches(markup, "東京")).toEqual(["東京"]);
  });

  it("bounds highlights in a message with thousands of identical characters", () => {
    expect(matches("x".repeat(75_000), "x")).toHaveLength(128);
    expect(matches("x", "  ")).toEqual([]);
  });
});
