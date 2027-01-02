import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";

import { buildConversationMarkdownBlocks, conversationRichBlockCopyText, conversationEntryText } from "@console-core";
import { mapFramesToTimelineEntries } from "../../../console-core/src/adapters";
import { buildConversationViewState } from "../../../console-core/src/adapters";
import { ConversationMarkdown, resolveMarkdownImage, resolveMarkdownLink, splitMarkdownChunks } from "./conversation-markdown";
import { ConversationRichContent } from "./conversation-rich-content";
import { ConversationTranscript } from "./conversation-transcript";
import { MARKDOWN_CORPUS, markdownEditSequence } from "./markdown-corpus";

function normalizedDom(input: Node): unknown {
  const node = input.cloneNode(true);
  node.normalize();
  if (node.nodeType === Node.TEXT_NODE) return node.textContent;
  if (!(node instanceof Element)) return null;
  return {
    tag: node.tagName,
    attributes: [...node.attributes].map((attribute) => [
      attribute.name,
      attribute.name === "style" ? (node as HTMLElement).style.cssText : attribute.value,
    ]).sort(([a], [b]) => a.localeCompare(b)),
    children: [...node.childNodes].map(normalizedDom),
  };
}

const doc = (source: string, streaming = false) => buildConversationMarkdownBlocks(source, { documentId: "row:text:0", streaming })[0];

describe("Markdown document renderer", () => {
  it("isolates definitions and footnote IDs across consecutive GFM parses", () => {
    const source = "Check [build][id] and [^note].\n\n[id]: https://example.test/a\n\n[^note]: Before";
    const renderBlock = (id: string, text: string) =>
      render(<ConversationMarkdown block={{ ...doc(text), id }} />).container;
    const first = renderBlock("first", source);
    const missing = renderBlock("missing", "Check [build][id] and [^note].");
    const last = renderBlock("last", source.replace("/a", "/b").replace("Before", "After"));
    expect(missing.querySelector("a")).toBeNull();
    expect(first.querySelector("a")?.getAttribute("href")).toBe("https://example.test/a");
    expect(last.querySelector("a")?.getAttribute("href")).toBe("https://example.test/b");
    expect(first.querySelector("[data-footnote-ref]")?.id).toContain("first");
    expect(last.querySelector("[data-footnote-ref]")?.id).toContain("last");
    expect(last.textContent).not.toContain("Before");
  });

  it("reuses only completed syntax and applies the current URL policy on remount", () => {
    const counts = renderCounts();
    try {
      const source = 'Read [details](https://example.test "Documentation") **now**.';
      const block = doc(source);
      const first = render(<ConversationMarkdown block={block} />);
      expect(first.getByRole("link")).toBeTruthy();
      first.unmount();
      const next = render(<ConversationMarkdown block={block} urlPolicy={{ resolveLink: () => null }} />);
      expect(next.queryByRole("link")).toBeNull();
      expect(next.container.textContent).toContain("details");
      expect(counts.MarkdownSourceChars).toBe(source.length);
      next.unmount();
      render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(2 * source.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("skips syntax retention for short but complex replies", () => {
    const counts = renderCounts();
    try {
      for (const source of ["* x\n".repeat(200), "**start**\n" + "x\n".repeat(520)]) {
        const block = doc(source);
        const before = counts.MarkdownSourceChars ?? 0;
        render(<ConversationMarkdown block={block} />).unmount();
        render(<ConversationMarkdown block={block} />).unmount();
        expect(counts.MarkdownSourceChars - before).toBe(2 * block.source.length);
      }
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("checks the source again for an edited block and skips oversized replies", () => {
    const counts = renderCounts();
    try {
      const block = { ...doc("**one**") };
      render(<ConversationMarkdown block={block} />).unmount();
      block.source = "**two**";
      const view = render(<ConversationMarkdown block={block} />);
      expect(view.container.querySelector("strong")?.textContent).toBe("two");
      view.unmount();
      const source = "**" + "z".repeat(8192) + "**";
      const large = doc(source);
      render(<ConversationMarkdown block={large} />).unmount();
      render(<ConversationMarkdown block={large} />);
      expect(counts.MarkdownSourceChars).toBe(14 + 2 * source.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("renders a completed plain paragraph with the same text and offsets as the parser", () => {
    const counts = renderCounts();
    try {
      const source = "It's ready,  batch 12-A. Done!";
      const { container } = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const streamed = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const paragraph = streamed.container.querySelector("p")!;
      expect(container.querySelector("p")!.outerHTML).toEqual(paragraph.outerHTML);
      streamed.rerender(<ConversationMarkdown block={doc(source)} />);
      expect(streamed.container.querySelector("p")).toBe(paragraph);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "Done: 50% (two batches).\n\nNext step; review the results!",
    "> Quoted  text.\n\nSecond paragraph.\n\n> Another quote.\n\n> Last.",
  ])("skips parsing only completed plain paragraphs and preserves markup for %j", (source) => {
    const counts = renderCounts();
    try {
      const done = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(done.container)).toBe(markup(live.container));
      const paragraph = live.container.querySelector("p");
      live.rerender(<ConversationMarkdown block={doc(source)} />);
      expect(live.container.querySelector("p")).toBe(paragraph);
      expect(conversationRichBlockCopyText(doc(source))).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "Check `config.retry_policy` and `worker_pool`.",
    "Status.\n\n> Restart `service.run()` now.",
    "## Change `env.prod`\n\nCheck `src/main.rs`.\n\n1. Restart `pool`\n   - Check `shard.status`",
    "Check `name` and **value**.",
    "Read `code` and [docs](https://example.test).",
    "Stage `v1.2.3`.\n\n- Read `https://example.test/item`",
  ])("preserves inline code markup, source ranges and copy text in saved prose %j", source => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      const code = live.container.querySelector("code")!;
      live.rerender(<ConversationMarkdown block={doc(source)} />);
      expect(live.container.querySelector("code")).toBe(code);
      expect(conversationRichBlockCopyText(doc(source))).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "Read [details](https://example.test) **now**.",
    "Intro.\n\nA **word**",
    "## A **bold** heading",
    "## Title\n\nSee [details](https://example.test)",
    "Here is a **short summary** with `inline code`, a [link](https://example.test/1) and *emphasis*.\n\n- Check `config.max = 3`\n- Read [the docs](http://example.test/a_b).",
    "> Try **again** and *then* [retry](https://example.test/retry).",
    "Read **this**.\n\nCheck https://docs.example.test/42 and contact ops@example.test. This is ~~old~~.",
    "> Reach Help7@support.example.org or visit http://kb.example.org/help/7.",
    "See https://example.test/a?x=1",
    "Email name+tag@example.test",
    "See https://example.test and ~old~",
    "Résumé du déploiement — prochaine étape…",
    "完成しました。\n\n確認してください！",
    "Εργασία Cafe\u0301.\n\n> Skicka till ops@example.org.",
    "𐐀elta is klaar. Zie https://example.org/?key=1.",
    "## 東京\n\n- أول تجربة\n- Третья задача",
    "Ready for *the **next** review*.",
    "Review **our *two drafted* options** before voting.",
    "Überprüfe *die **neuen** Änderungen*.",
    "Read [build](https://example.test).\n\nSee https://example.test/?id=7.\n\nA *nested **example** here*.",
    "Visit https://example.org/jobs?run_id=alpha-42 and notify ops+build@example.test. Remove ~old results~.",
    "> Email first.last+prod-team@service.example.org or check http://status.example.net?day=Friday.",
    "- See https://example.org/build/7?id=4 and replace ~one~ with ~~two~~.",
    "Read [guidance](https://docs.example.org).\n\nContact user+tag@example.org. Update ~this~.",
    "- Check https://example.test and ~~remove this~~.",
  ])("renders simple inline spans with the parser's markup, offsets and copy text in %j", source => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const parsed = render(<ConversationMarkdown block={doc(source)} urlPolicy={{ resolveLink: url => url }} />);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(parsed.container));
      expect(markup(saved.container)).toBe(markup(live.container));
      expect(conversationRichBlockCopyText(doc(source))).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "A *nested **phrase** with punctuation!*",
    "Read **the *latest* results **.",
    "A *nested **example***.",
    "Try *a **nested** example*again.",
    "See https://example.org/?key=1&key=2.",
    "東京 &amp; 京都",
    "Åtgärd [manual](./book#chapter).",
    "Open [relative](//other.host) or [encoded](./file%20name).",
    "See http://example.test/job?tag=done_. Contact ops+help@example.org.",
    "Browse https://example.org/path?x=3&amp;y=2 with ~notes~.",
    "Visit https://example.test?sort=a%20b before emailing me+test@example.org.",
    "Write to help+on_call@example.test or browse https://example.org.",
    "Contact ops+help@example.org and review ~~unfinished~.",
    "Contact ops+help@example.org or [see this][1].\n\n[1]: /manual",
  ])("keeps ambiguous autolinks and surrounding markup on the parser for %j", source => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const parsed = render(<ConversationMarkdown block={doc(source)} urlPolicy={{}} />);
      expect(saved.container.querySelector(".cc-markdown-document")!.innerHTML)
        .toBe(parsed.container.querySelector(".cc-markdown-document")!.innerHTML);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "Read `code` and [docs](/local).",
    "Review **the *last* change**. Open [details](/environment/2).",
    "Check [one](https://example.org) and *see **the** sample*. Read [result](../ok).",
    "Über **den *nächsten* Schritt**. Siehe `test` und [Plan](./plan).",
    "Åtgärd [manual](./book).",
    "Review [the plan](../plans/p1.md) with *the **new** team*.",
    "See [one](https://example.org) and [two](./manual).",
    "> Read [docs](./README.md) or use **the *other* guide**.",
    "Open `job.status` and [docs](./README.md) for *the **next** step*.",
  ])("keeps local labels inert and positioned until a resolver is supplied in %j", source => {
    const counts = renderCounts();
    try {
      const block = doc(source);
      const saved = render(<ConversationMarkdown block={block} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      const local = saved.container.querySelector("span[data-source-start]")!;
      const start = Number(local.getAttribute("data-source-start"));
      const end = Number(local.getAttribute("data-source-end"));
      expect(source.slice(start, end)).toContain("[" + local.textContent + "](");
      expect(local.closest("a")).toBeNull();
      const label = local.textContent;
      const resolveLink = vi.fn((url: string) => url.startsWith("https:") ? url : "/resolved");
      saved.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink }} />);
      expect(saved.container.querySelector('a[href="/resolved"]')?.textContent).toBe(label);
      expect(resolveLink).toHaveBeenCalledTimes(source.includes("https:") ? 2 : 1);
      expect(conversationRichBlockCopyText(block)).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("respects the active host policy for otherwise simple saved links", () => {
    const block = doc("Read [the docs](https://example.test/a) **now**.");
    const view = render(<ConversationMarkdown block={block} />);
    expect(view.getByRole("link").getAttribute("rel")).toBe("noopener noreferrer");
    const resolveLink = vi.fn(() => null);
    view.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink }} />);
    expect(resolveLink).toHaveBeenCalledTimes(1);
    expect(resolveLink).toHaveBeenCalledWith("https://example.test/a");
    expect(view.queryByRole("link")).toBeNull();
    expect(view.container.textContent).toBe("Read the docs now.");
    view.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink: () => "/local" }} />);
    expect(view.getByRole("link").getAttribute("href")).toBe("/local");
    expect(view.getByRole("link").hasAttribute("target")).toBe(false);
  });

  it("sends saved autolinks through the current resolver whenever a host policy applies", () => {
    const block = doc("Contact ops@example.test or visit https://example.test.");
    const view = render(<ConversationMarkdown block={block} />);
    const [mail, site] = view.getAllByRole("link");
    expect(mail.getAttribute("href")).toBe("mailto:ops@example.test");
    expect(mail.hasAttribute("target")).toBe(false);
    expect(site.getAttribute("rel")).toBe("noopener noreferrer");
    const resolveLink = vi.fn((url: string) => url.startsWith("mailto:") ? null : "/local");
    view.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink }} />);
    expect(resolveLink.mock.calls).toEqual([["mailto:ops@example.test"], ["https://example.test"]]);
    expect(view.getByRole("link").getAttribute("href")).toBe("/local");
    expect(view.container.textContent).toBe(block.source);
  });

  it("parses a later relative link together with earlier formatted paragraphs", () => {
    const block = doc("Read **the report** at [one](https://example.test/a).\n\nThen open [two](/local).");
    const view = render(<ConversationMarkdown block={block} />);
    expect(view.getAllByRole("link").map(link => link.textContent)).toEqual(["one"]);
    const resolveLink = vi.fn((url: string) => url);
    view.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink }} />);
    expect(resolveLink.mock.calls).toEqual([["https://example.test/a"], ["/local"]]);
    expect(view.getAllByRole("link").map(link => link.textContent)).toEqual(["one", "two"]);
  });

  it.each([
    "See ![image](https://example.test/image)", "See [x](javascript:alert(1))",
    "See [x](https://example.test/a%20b)", "See [a *label*](https://example.test)",
    "See **space **", "See ***nested***", "See **bold**and", "See **bold** and www.example.test",
    "See [x](https://example.test)\n\n[ref]: ./target",
    "See https://example.test/a?x=1&limit=2", "Email name++tag@example.test", "Try https://example.test, thanks.",
    "See https://example.test and ~old ~", "Use https://example.test and ~~two *words*~~.",
    "See https://example.test and www.other.test", "Review https://example.test and a@host.12",
  ])("parses the whole document around other formatting in %j", source => {
    const counts = renderCounts();
    try {
      render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "Check `open", "Two ``ticks``.", "Read `left``right`.", "Check ` padded `.",
    "Read `soft\nbreak`.", "Escape \\`code`.", "See www.example.test and `code`.",
    "Read `code` and [docs](/local?q=1).", "Check `name` and **value**suffix.",
  ])("uses the full parser around ambiguous backticks or other markup in %j", source => {
    const counts = renderCounts();
    try {
      render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "A soft\nbreak", "A hard  \nbreak", "Two\r\n\r\nLines", "Trailing ", "Extra\n\n\nGap",
    "> > nested", "> quoted\ncontinued", "> - list", "    code", "```ts title\nlet n = 1;\n```",
    "See WwW.example.test", "A &#42; marker", "A ***word***", "[a][ref]\n\n[ref]: /url",
    "Heading\n:---\nvalue", "- [x] done",
  ])("parses the entire reply when a later block has syntax or whitespace in %j", (tail) => {
    const counts = renderCounts();
    try {
      const source = `Intro.\n\n${tail}`;
      render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    ["A WwW.example.test link", "a"],
    ["1. Ready", "ol"],
    ["A **word**", "strong"],
    ["Status\n---", "h2"],
  ])("keeps syntax in short paragraphs for %j", (source, selector) => {
    const { container } = render(<ConversationMarkdown block={doc(source)} />);
    expect(container.querySelector(selector)).not.toBeNull();
  });

  for (const fixture of MARKDOWN_CORPUS) {
    it(`renders ${fixture.id}, prefixes and edits without altering source`, () => {
      const { container, rerender } = render(<ConversationMarkdown block={doc(fixture.source)} />);
      expect(container.querySelector(fixture.selector)).not.toBeNull();
      for (const source of markdownEditSequence(fixture.source)) {
        if (!source) continue;
        rerender(<ConversationMarkdown block={doc(source, true)} />);
        const actual = container.querySelector(".cc-markdown-document")!;
        const fresh = document.createElement("div");
        fresh.innerHTML = renderToStaticMarkup(<ConversationMarkdown block={doc(source, true)} />);
        expect(normalizedDom(actual)).toEqual(normalizedDom(fresh.firstElementChild!));
        expect(conversationRichBlockCopyText(doc(source))).toBe(source);
      }
      rerender(<ConversationMarkdown block={doc(fixture.source)} />);
      expect(container.querySelector(fixture.selector)).not.toBeNull();
    });
  }

  it("parses nested emphasis and explicit links with the original offsets and host policy", () => {
    const source = "Results for [build 1](https://example.test/1) and `job.name`.\n\nRead [docs](./README.md) with *some **nested** emphasis*.";
    const resolveLink = vi.fn((url: string) => url.startsWith("./") ? "/manual" : url);
    const saved = render(<ConversationMarkdown block={doc(source)} urlPolicy={{ resolveLink }} />);
    expect(resolveLink.mock.calls).toEqual([["https://example.test/1"], ["./README.md"]]);
    expect(saved.getAllByRole("link").map(link => link.getAttribute("href"))).toEqual(["https://example.test/1", "/manual"]);
    expect(saved.container.querySelector("em strong")?.textContent).toBe("nested");
    const live = render(<ConversationMarkdown block={doc(source, true)} urlPolicy={{ resolveLink }} />);
    const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
    expect(markup(saved.container)).toBe(markup(live.container));
    expect(conversationRichBlockCopyText(doc(source))).toBe(source);
  });

  it.each([
    ["Also see https://other.test", 'a[href="https://other.test"]'],
    ["Also see WwW.other.test", 'a[href="http://WwW.other.test"]'],
    ["Contact me@other.test", 'a[href="mailto:me@other.test"]'],
    ["See https&#58;//other.test", 'a[href="https://other.test"]'],
    ["See https\\://other.test", 'a[href="https://other.test"]'],
    ["See ~old~", "del"],
    ["- [X] checked", "input:checked"],
    ["Check [^a]\n\n[^a]: note", "a[data-footnote-ref]"],
    ["Header\n:---\nValue", "td"],
    ["See `[open`](https://other.test)", 'a[href="https://other.test"]'],
  ])("keeps GFM around an explicit link followed by %j", (tail, selector) => {
    const source = "Read [docs](https://example.test).\n\n" + tail;
    const view = render(<ConversationMarkdown block={doc(source)} />);
    expect(view.container.querySelector(selector)).not.toBeNull();
  });

  // Test each trigger in isolation. A second marker could enable all GFM
  // extensions and mask a missing case in plugin selection.
  it.each([
    ["Heading\n:---\nvalue", "td"],
    ["Heading\n---:\nvalue", "td"],
    ["Heading\n---\nvalue", "h2"],
    ["- [X] done", "input:checked"],
    ["- [\t] next", "input[type=checkbox]"],
    ["~old~", "del"],
    ["[^a]\n\n[^a]: Evidence", "a[data-footnote-ref]"],
    ["x@example.test", 'a[href="mailto:x@example.test"]'],
    ["WwW.example.test", 'a[href="http://WwW.example.test"]'],
    ["https&colon;//example.test", 'a[href="https://example.test"]'],
    ["https&#58;//example.test", 'a[href="https://example.test"]'],
    ["https\\://example.test", 'a[href="https://example.test"]'],
    ["| Site |\n| --- |\n| https://example.test |", 'td a[href="https://example.test"]'],
  ])("preserves Markdown semantics for %j", (source, selector) => {
    const { container } = render(<ConversationMarkdown block={doc(source)} />);
    expect(container.querySelector(selector)).not.toBeNull();
  });

  it.each([
    "## Results\n\n> Try **again**.\n\nDone.",
    "> Report.\n\n- Check health\n- Restart\n\n> Check `status`.",
    "Example.\n\n```sh\nls\n```\n\n> Read [the guide](https://example.test).",
    "## Results\n\n> One note.\n\n> Another.",
    "## Results",
    "Intro.\n\n```ts\nlet n = 1;\n```",
    "Intro.\n\n# Findings\n\nThe `worker` is healthy.\n\n###### Next steps\n\nCheck again.",
    "Run this command.\n\n```sh\ngit status\n```",
    "Summary.\n\n```ts\n  line();\n\n  done();\n```\n\nNext step.",
    "## Example\n\n```\n```",
  ])("renders saved headings and examples with the parser's exact markup and offsets in %j", source => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      expect(conversationRichBlockCopyText(doc(source))).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    ["## A **bold _nested_** heading", "h2 strong em"],
    ["## Report\n\n> Summary\ncontinued", "blockquote p"],
    ["## Report\n\n> > Nested", "blockquote blockquote"],
    ["## Report\n\n> - First", "blockquote ul"],
    ["## Report\n\n> One\n> Two", "blockquote p"],
    ["## Heading ###", "h2"],
    ['## Title\n\nSee [details](https://example.test "title")', "a"],
    ["Try this.\n\n```ts title\nline();\n```", "pre"],
    ["Try this.\n\n```sh\nls", "pre"],
  ])("parses the entire document for unsupported headings and examples in %j", (source, selector) => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      expect(saved.container.querySelector(selector)).not.toBeNull();
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "## Results",
    "## Results\n\n> Read the summary.",
    "## Results\n\n- Check the log\n- Done",
    "| Name | Count |\n| --- | ---: |\n| Reports | 4 |",
    "Example.\n\n```ts\nrun();\n```",
  ])("keeps the final newline outside the last saved block in %j", body => {
    const source = body + "\n";
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      expect(conversationRichBlockCopyText(doc(source))).toBe(source);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("renders a long saved report directly and still parses the whole source for a later reference", () => {
    const code = "  const value = read('https://example.test/data');\n".repeat(240);
    const report = "## Results\n\n- Inspect `value`\n- Confirm\n\n```ts\n" + code + "```\n\nFinal **result**.\n";
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(report)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(report, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      expect(saved.container.querySelector("pre code")?.textContent).toBe(code);
      const source = report + "\nSee [docs][ref].\n\n[ref]: /local\n";
      const before = counts.MarkdownSourceChars;
      const resolveLink = vi.fn(() => "/resolved");
      saved.rerender(<ConversationMarkdown block={doc(source)} urlPolicy={{ resolveLink }} />);
      expect(counts.MarkdownSourceChars - before).toBe(source.length);
      expect(resolveLink).toHaveBeenCalledWith("/local");
      expect(saved.container.querySelector("a")?.getAttribute("href")).toBe("/resolved");
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("falls back without truncating the source past the saved report line limit", () => {
    const source = "## Log\n\n```txt\n" + "line\n".repeat(2044) + "```\n\nLast **entry**.";
    const counts = renderCounts();
    try {
      const { container } = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      expect(container.querySelector("strong")?.textContent).toBe("entry");
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("renders plain saved tables directly and keeps the live table on completion", () => {
    const counts = renderCounts();
    try {
      const source = "| Item | Cost |\n| :- | -: |\n| Router | 12 |";
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const table = live.container.querySelector("table");
      expect(table?.outerHTML).toBe(saved.container.querySelector("table")?.outerHTML);
      live.rerender(<ConversationMarkdown block={doc(source)} />);
      expect(live.container.querySelector("table")).toBe(table);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    "| Name | Cost |\n| :- | -: |\n| `router_v2` | 12 |",
    "| **Task** | Result |\n| :--: | --- |\n| **Run tests** | **Passed** |",
    "## Résumé\n\n| `field` | Name | Delta |\n| --- | --- | ---: |\n|  `app/main.ts`  | **Build** | 12 ms |\n| `config.max = 3` | Next | `+1` |\n\nDone.\n",
  ])("renders simple formatted table cells directly with exact source ranges in %j", source => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
      for (const code of saved.container.querySelectorAll("code")) {
        const { sourceStart, sourceEnd } = code.dataset;
        expect(source.slice(Number(sourceStart), Number(sourceEnd))).toBe("`" + code.textContent + "`");
      }
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each(["` padded `", "`a\\|b`", "``a`b``", "**a *b* c**", "[Open](app:item)", "www.example.test", "\u00a0`name`\u00a0"])(
    "keeps the whole table on the parser for ambiguous or linked cells in %j", cell => {
      const source = "| Field | Value |\n| --- | --- |\n| `setting` | " + cell + " |";
      const counts = renderCounts();
      try {
        const saved = render(<ConversationMarkdown block={doc(source)} />);
        expect(counts.MarkdownSourceChars).toBe(source.length);
        const live = render(<ConversationMarkdown block={doc(source, true)} />);
        expect(saved.container.querySelector("table")?.outerHTML).toBe(live.container.querySelector("table")?.outerHTML);
      } finally {
        delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
      }
    },
  );

  it("applies the current link policy even after a plain table", () => {
    const block = doc("| Item |\n| --- |\n| Router |\n\n[Open](app:router)");
    const view = render(<ConversationMarkdown block={block} urlPolicy={{ resolveLink: () => "/console" }} />);
    expect(view.getByRole("link").getAttribute("href")).toBe("/console");
    view.rerender(<ConversationMarkdown block={block} urlPolicy={{ resolveLink: () => "javascript:alert(1)" }} />);
    expect(view.queryByRole("link")).toBeNull();
    expect(view.container.querySelector("td")?.textContent).toBe("Router");
  });

  it.each([
    "| Name | Wait |\n|---|---:|\n| router | 12 ms |",
    "## Findings\n\nReport.\n\n| A | B | C |\n| :-- |:--:|---:|\n| | 0.2% | two  words |\n\n```ts\none\n\ntwo\n```\n\nEnd.",
    "| Site |\n| --- |\n| www.example.test |",
    "| Details |\n|---|\n| **bold** |\n\nAfter.",
    "| Left | Right |\n| --- | --- |\n| short |",
  ])("matches the full parser for completed tables, surrounding blocks and offsets in %j", (source) => {
    const completed = render(<ConversationMarkdown block={doc(source)} />);
    const streaming = render(<ConversationMarkdown block={doc(source, true)} />);
    const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
    expect(markup(completed.container)).toBe(markup(streaming.container));
  });

  it.each([
    "```\n```",
    "```c++\n\tint n = 1;\n\n```\n",
    "```ts\nconst url = 'https://example.test';\n```",
  ])("renders a saved code fence with the parser's markup and offsets for %j", (source) => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownLiteralSourceChars).toBe(source.length);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownFullSourceChars).toBe(source.length);
      expect(counts.MarkdownSourceChars).toBe(2 * source.length);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("parses the whole reply when a fence closes before the last line", () => {
    const source = "```ts\none\n```\n\n[docs](https://example.test)\n\n```\ntwo\n```";
    const view = render(<ConversationMarkdown block={doc(source)} />);
    expect(view.container.querySelectorAll("pre")).toHaveLength(2);
    expect(view.getByRole("link").textContent).toBe("docs");
  });

  it.each(["", "  next();  \n\n", "| literal row |\n"])("copies the exact code after a saved table (%j)", async code => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      const source = "| Item |\n| --- |\n| Value |\n\n```c++\n" + code + "\n```";
      const { container } = render(<ConversationMarkdown block={doc(source)} />);
      expect(container.querySelector("td")).toHaveTextContent("Value");
      expect(container.querySelector("[data-language]")).toHaveAttribute("data-language", "c++");
      const copy = screen.getByRole("button", { name: "Copy code" });
      if (code === "") {
        expect(copy).toBeDisabled();
        expect(writeText).not.toHaveBeenCalled();
      } else {
        await act(async () => fireEvent.click(copy));
        expect(writeText).toHaveBeenCalledWith(code);
      }
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it.each([
    "- First\n- Second",
    "Check the results.\n\n1. Inspect the logs\n2. Review\n   - Check counts\n   - Verify status\n3. Finish\n\n```sh\nexit 0\n```",
    "## Plan\n\n- Parent\n  - First\n  - Next\n- Done\n\nEnd.",
  ])("renders saved tight lists with the parser's markup and offsets for %j", (source) => {
    const counts = renderCounts();
    try {
      const saved = render(<ConversationMarkdown block={doc(source)} />);
      expect(counts.MarkdownSourceChars ?? 0).toBe(0);
      const live = render(<ConversationMarkdown block={doc(source, true)} />);
      expect(counts.MarkdownSourceChars).toBe(source.length);
      const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
      expect(markup(saved.container)).toBe(markup(live.container));
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it.each([
    ["- First\n\n- Second", "li p"],
    ["1. First\n2. Next\n   - **nested**", "li strong"],
    ["- First\n  continuation\n- Last", "li"],
    ["- See www.example.test", "li a"],
    ["- [x] Done", "li input:checked"],
  ])("keeps the full parser for complex lists in %j", (source, selector) => {
    const view = render(<ConversationMarkdown block={doc(source)} />);
    expect(view.container.querySelector(selector)).not.toBeNull();
    const live = render(<ConversationMarkdown block={doc(source, true)} />);
    const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
    expect(markup(view.container)).toBe(markup(live.container));
  });

  it("copies only the code, preserving its whitespace without adding controls to the quoted text", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      const code = "  list()  \n  print('hello')\n";
      const { container, rerender } = render(<ConversationMarkdown block={doc("```py\n" + code + "\n```")} />);
      expect(container.querySelector("[data-language]")).toHaveAttribute("data-language", "py");
      expect(container.textContent).toBe(code + "\n");
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy code" })));
      expect(writeText).toHaveBeenLastCalledWith(code);
      const json = '{ "items": [1, 2] }\n';
      rerender(<ConversationMarkdown block={doc(json)} />);
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy code" })));
      expect(writeText).toHaveBeenLastCalledWith(json);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps root, descendants and visible selection on completion of unchanged source", () => {
    const source = "Selected **text** stays\n\n[link](https://example.test)";
    const { container, rerender } = render(<ConversationRichContent blocks={[doc(source, true)]} richStyle="streaming" />);
    const root = container.querySelector(".cc-markdown-document");
    const paragraph = container.querySelector("p")!;
    const text = paragraph.firstChild!;
    const range = document.createRange();
    range.setStart(text, 0); range.setEnd(text, 8);
    window.getSelection()!.removeAllRanges(); window.getSelection()!.addRange(range);
    rerender(<ConversationRichContent blocks={[doc(source)]} />);
    expect(container.querySelector(".cc-markdown-document")).toBe(root);
    expect(container.querySelector("p")).toBe(paragraph);
    expect(window.getSelection()!.toString()).toBe("Selected");
    expect(paragraph.getAttribute("data-source-start")).toBe("0");
    expect(paragraph.getAttribute("data-source-end")).toBe(String(source.indexOf("\n\n")));
  });

  it("escapes raw HTML and never loads images by default", () => {
    const source = '<script>window.attack=1</script>\n\n<img src="x" onerror="attack()">\n\n![secret](https://tracker.test/pixel)\n\n[bad](javascript:alert%281%29)';
    const { container } = render(<ConversationMarkdown block={doc(source)} />);
    expect(container.querySelector("script,img,a")).toBeNull();
    expect(container.textContent).toContain("<script>");
    expect(container.textContent).toContain("secret");
  });

  it("uses distinct link and image policy and safe external attributes", () => {
    const { container, rerender } = render(<ConversationMarkdown block={doc('[safe](https://example.test) [local](/route) [fragment](#part) ![photo](/photo)')} />);
    expect(screen.getByText("safe").closest("a")?.rel).toBe("noopener noreferrer");
    expect(screen.getByText("local").closest("a")).toBeNull();
    expect(screen.getByText("fragment").closest("a")?.getAttribute("href")).toBe("#part");
    rerender(<ConversationMarkdown block={doc('[local](app:item) ![photo](/photo)')} urlPolicy={{
      resolveLink: (url) => url === "app:item" ? "/authorized/item" : null,
      resolveImage: (url) => url === "/photo" ? "blob:https://console.test/approved" : null,
    }} />);
    expect(container.querySelector("a")?.getAttribute("href")).toBe("/authorized/item");
    expect(container.querySelector("img")?.getAttribute("src")).toBe("blob:https://console.test/approved");
    for (const url of ["javascript:attack()", "data:text/html,attack", "file:///secret", "//evil.test", "java\nscript:attack()"] ) {
      expect(resolveMarkdownLink(url, { resolveLink: () => url })).toBeNull();
      expect(resolveMarkdownImage(url, { resolveImage: () => url })).toBeNull();
    }
    expect(resolveMarkdownLink("unknown:item")).toBeNull();
    expect(resolveMarkdownLink("/relative")).toBeNull();
    expect(resolveMarkdownImage("https://example.test/image")).toBeNull();
  });

  it("opts reusable hosts in through the real shared mapper and forwards URL policy", () => {
    const frames = [{ id: "reply", event: "interaction_complete", data: { result: " [local](/route) ![photo](/photo)\n" }, timestampMs: 1 }];
    const legacy = mapFramesToTimelineEntries(null, frames);
    const entries = mapFramesToTimelineEntries(null, frames, { textMode: "markdown" });
    expect(legacy[0].kind === "message" && legacy[0].blocks?.[0].type).toBe("paragraph");
    expect(conversationEntryText(entries[0])).toBe(" [local](/route) ![photo](/photo)\n");
    const viewState = buildConversationViewState({ memberId: "test", agentLabel: "Test", entries });
    const { container } = render(<ConversationTranscript viewState={viewState} markdownUrlPolicy={{ resolveLink: (url) => url, resolveImage: (url) => url }} />);
    expect(container.querySelector('a[href="/route"]')).not.toBeNull();
    expect(container.querySelector('img[src="/photo"]')).not.toBeNull();
  });

  it("leaves caller-built legacy blocks and typed images on their existing path", () => {
    const { container } = render(<ConversationRichContent blocks={[
      { type: "paragraph", text: "# literal heading" },
      { type: "image", src: "https://example.test/typed.png", mediaType: "image/png", alt: "Typed image" },
    ]} />);
    expect(container.querySelector("h1")).toBeNull();
    expect(container.querySelector("img")?.src).toBe("https://example.test/typed.png");
  });
});

/** Replies shaped like streamed assistant output: headings, loose and tight
 * lists, fences holding blank lines, tables, quotes, an HTML comment, CRLF. */
const STREAMED_REPLIES = [
  ...MARKDOWN_CORPUS.filter((fixture) => fixture.id !== "json").map((fixture) => fixture.source),
  "## Status\n\nHere is a **summary** with `code` and a [link](https://example.test).\n\n- first\n- second\n\n- loose third\n\n  continued paragraph\n\n```ts\nconst a = 1;\n\nconst b = 2;\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n> quoted\n\n> again\n\nDone.",
  "1. one\n2. two\n\n3. three\n\n    indented code\n\nafter\n\n<!-- note\n\nstill a comment -->\n\ntail *text*",
  "# Title\r\n\r\nFirst paragraph.\r\n\r\n~~~\r\nfenced\r\n\r\nmore\r\n~~~\r\n\r\nLast.\r\n",
];

function renderCounts(): Record<string, number> {
  const sink: Record<string, number> = {};
  (globalThis as { __consoleRenderCounts?: Record<string, number> }).__consoleRenderCounts = sink;
  return sink;
}

describe("Streaming Markdown chunks", () => {
  it("splits only where every earlier block is closed, and boundaries survive growth", () => {
    expect(splitMarkdownChunks("a\n\nb\n\nc").map((chunk) => chunk.source)).toEqual(["a\n\n", "b\n\n", "c"]);
    // Fences, list continuations, list items and HTML blocks span blank lines.
    expect(splitMarkdownChunks("```\nx\n\ny\n```\n\nz").map((chunk) => chunk.source)).toEqual(["```\nx\n\ny\n```\n\n", "z"]);
    expect(splitMarkdownChunks("- a\n\n  more\n\n- b\n\nend")).toHaveLength(2);
    expect(splitMarkdownChunks("<!-- a\n\nb -->\n\nc").map((chunk) => chunk.source)).toEqual(["<!-- a\n\nb -->\n\n", "c"]);
    // An open line that may still become a list marker closes nothing yet.
    expect(splitMarkdownChunks("a\n\n-")).toHaveLength(1);
    expect(splitMarkdownChunks("a\n\n1")).toHaveLength(1);
    for (const reply of STREAMED_REPLIES) {
      const full = splitMarkdownChunks(reply);
      expect(full.map((chunk) => chunk.source).join("")).toBe(reply);
      for (let cut = 0; cut <= reply.length; cut += 1) {
        const closed = splitMarkdownChunks(reply.slice(0, cut)).slice(0, -1);
        expect(closed).toEqual(full.slice(0, closed.length));
      }
    }
  });

  it.each(["Here is the code:", "Überprüfe diese Version.", "Try this"])(
    "uses the literal parser after an adjacent introduction %j", intro => {
      const counts = renderCounts();
      try {
        const prefix = intro + "\n```ts\n";
        const view = render(<ConversationMarkdown block={doc(prefix.slice(0, -1), true)} />);
        const code = view.container.querySelector("pre code");
        const paragraph = view.container.querySelector("p");
        counts.MarkdownSourceChars = 0;
        const open = prefix + "run();\n".repeat(240);
        view.rerender(<ConversationMarkdown block={doc(open, true)} />);
        expect(counts.MarkdownSourceChars).toBe(open.length);
        expect(counts.MarkdownLiteralSourceChars).toBe(open.length);
        expect(code?.textContent).toBe(open.slice(prefix.length));
        const closed = open + "```\n";
        view.rerender(<ConversationMarkdown block={doc(closed)} />);
        expect(view.container.querySelector("pre code")).toBe(code);
        expect(view.container.querySelector("p")).toBe(paragraph);
        const whole = render(<ConversationMarkdown block={doc(closed)} />);
        const markup = (root: HTMLElement) => root.querySelector(".cc-markdown-document")!.innerHTML;
        expect(markup(view.container)).toBe(markup(whole.container));
      } finally {
        delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
      }
    },
  );

  it.each(["- An item", "    indented", "See [ref]", "Note  ", "> Quote", "Line\nTwo"])(
    "keeps the full streaming chunk for a nonliteral introduction %j", intro => {
      const source = intro + "\n```ts\nrun();";
      const counts = renderCounts();
      try {
        render(<ConversationMarkdown block={doc(source, true)} />);
        expect(counts.MarkdownSourceChars).toBe(source.length);
      } finally {
        delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
      }
    },
  );

  it("counts the entire growing literal fence on each parse and the full parser on close", () => {
    const counts = renderCounts();
    try {
      const prefix = "```js\n";
      const reply = (body: string) => <ConversationMarkdown block={doc(prefix + body, true)} />;
      const view = render(reply("foo\n"));
      let lengths = 0;
      for (let n = 1; n <= 100; n++) {
        const body = "foo\n".repeat(n);
        view.rerender(reply(body));
        lengths += prefix.length + body.length;
        expect(counts.MarkdownLiteralSourceChars).toBe(lengths);
        expect(counts.MarkdownSourceChars).toBe(lengths);
        expect(counts.MarkdownFullSourceChars ?? 0).toBe(0);
      }
      expect(lengths).toBe(20_800);
      const closed = "foo\n".repeat(100) + "```";
      view.rerender(reply(closed));
      expect(counts.MarkdownFullSourceChars).toBe(prefix.length + closed.length);
      expect(counts.MarkdownLiteralSourceChars).toBe(lengths);
      expect(counts.MarkdownSourceChars).toBe(lengths + prefix.length + closed.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("keeps the code node when a growing fence closes and later links resolve", () => {
    const counts = renderCounts();
    try {
      const open = "```ts\nconst url = 'https://example.test';\n";
      const view = render(<ConversationMarkdown block={doc(open, true)} />);
      const code = view.container.querySelector("pre code");
      expect(code?.textContent).toBe(open.slice(6));
      expect(view.queryByRole("link")).toBeNull();
      view.rerender(<ConversationMarkdown block={doc(open + "\n``", true)} />);
      expect(code?.textContent).toBe(open.slice(6) + "\n``\n");
      expect(counts.MarkdownLiteralSourceChars).toBe(2 * open.length + 3);
      expect(counts.MarkdownFullSourceChars ?? 0).toBe(0);
      const closed = open + "\n```\n\n[docs](https://example.test)";
      view.rerender(<ConversationMarkdown block={doc(closed, true)} />);
      expect(view.container.querySelector("pre code")).toBe(code);
      expect(code?.textContent).toBe(open.slice(6) + "\n");
      expect(view.getByRole("link").textContent).toBe("docs");
      expect(counts.MarkdownFullSourceChars).toBe(closed.length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("parses only the open tail per streamed token", () => {
    const reply = STREAMED_REPLIES.at(-3)!;
    const prefix = reply.slice(0, reply.lastIndexOf("Done"));
    const counts = renderCounts();
    try {
      const { rerender } = render(<ConversationMarkdown block={doc(prefix, true)} />);
      counts.MarkdownSourceChars = 0;
      rerender(<ConversationMarkdown block={doc(`${prefix}Do`, true)} />);
      expect(counts.MarkdownSourceChars).toBe("Do".length);
    } finally {
      delete (globalThis as { __consoleRenderCounts?: unknown }).__consoleRenderCounts;
    }
  });

  it("closing a block changes no rendered node: the open tail was already Markdown", () => {
    const { container, rerender } = render(<ConversationMarkdown block={doc("Intro with **bold**\n\n", true)} />);
    const intro = container.querySelector("p")!;
    const bold = intro.querySelector("strong")!;
    rerender(<ConversationMarkdown block={doc("Intro with **bold**\n\nNext", true)} />);
    expect(container.querySelector("p")).toBe(intro);
    expect(intro.querySelector("strong")).toBe(bold);
    expect(container.querySelectorAll("p")).toHaveLength(2);
  });

  for (const [index, reply] of STREAMED_REPLIES.entries()) {
    it(`a streamed reply completes to the DOM of a whole parse (${index})`, () => {
      const { container, rerender } = render(<ConversationMarkdown block={doc(reply.slice(0, 1), true)} />);
      for (let cut = 2; cut <= reply.length; cut += 7) rerender(<ConversationMarkdown block={doc(reply.slice(0, cut), true)} />);
      rerender(<ConversationMarkdown block={doc(reply, true)} />);
      const firstBlock = container.querySelector(".cc-markdown-document")!.firstElementChild;
      rerender(<ConversationMarkdown block={doc(reply)} />);
      // A client render, as static markup through innerHTML folds CRLF.
      const whole = render(<ConversationMarkdown block={doc(reply)} />).container;
      expect(normalizedDom(container.querySelector(".cc-markdown-document")!)).toEqual(normalizedDom(whole.querySelector(".cc-markdown-document")!));
      // Completion keeps the rendered nodes unless definitions resolve across blocks.
      if (!/^ {0,3}\[[^\]\n]+\]:/mu.test(reply)) expect(container.querySelector(".cc-markdown-document")!.firstElementChild).toBe(firstBlock);
    });
  }
});
