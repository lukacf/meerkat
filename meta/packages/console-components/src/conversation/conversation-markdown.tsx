import { Fragment, memo, useMemo, useRef, type ReactNode } from "react";
import ReactMarkdown, { type Components, type Options } from "react-markdown";
import { gfmTable } from "micromark-extension-gfm-table";
import { gfmTableFromMarkdown } from "mdast-util-gfm-table";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

import type { ConversationRichMarkdownBlock } from "@console-core";
import { ScrollablePre, TableWrap } from "./scrollable-content";
import { CopyButton } from "../copy-button";

/** URL decisions are presentation policy. Resolvers must not fetch or grant access. */
export interface MarkdownUrlPolicy {
  resolveLink?: (url: string) => string | null;
  resolveImage?: (url: string) => string | null;
}

function cleanUrl(url: string): string | null {
  const value = url.trim();
  if (!value || /[\u0000-\u001f\u007f]/u.test(value) || value.startsWith("//")) return null;
  if (/^(?:javascript|vbscript|data|file):/iu.test(value)) return null;
  return value;
}

export function resolveMarkdownLink(url: string, policy?: MarkdownUrlPolicy): string | null {
  const source = cleanUrl(url);
  if (!source) return null;
  const resolved = policy?.resolveLink ? policy.resolveLink(source) : source;
  if (resolved === null) return null;
  const value = cleanUrl(resolved);
  if (!value) return null;
  if (/^(?:https?:\/\/|mailto:|#)/iu.test(value)) return value;
  // Relative and app links require an explicit host resolver. Its output still
  // cannot introduce executable or unrecognized schemes.
  if (policy?.resolveLink && !/^[a-z][a-z\d+.-]*:/iu.test(value)) return value;
  return null;
}

export function resolveMarkdownImage(url: string, policy?: MarkdownUrlPolicy): string | null {
  const source = cleanUrl(url);
  if (!source || !policy?.resolveImage) return null;
  const resolved = policy.resolveImage(source);
  if (resolved === null) return null;
  const value = cleanUrl(resolved);
  if (!value) return null;
  return /^(?:https?:\/\/|blob:)/iu.test(value) || !/^[a-z][a-z\d+.-]*:/iu.test(value) ? value : null;
}

type PositionedNode = { position?: { start: { offset?: number }; end: { offset?: number } } } | undefined;

/** Source offsets of a rendered node; `base` places a chunk within its document. */
function sourcePosition(node: PositionedNode, base = 0) {
  const start = node?.position?.start.offset;
  const end = node?.position?.end.offset;
  return {
    "data-source-start": start === undefined ? undefined : start + base,
    "data-source-end": end === undefined ? undefined : end + base,
  };
}

// Only the frozen grammar is shared. Per-document transformations, URL
// policies and footnote prefixes remain on each ReactMarkdown processor.
function createGfmParser() {
  return unified().use(remarkParse).use(remarkGfm).freeze().parser;
}
let gfmParser: ReturnType<typeof createGfmParser>;
const plugins: Options["remarkPlugins"] = [function parseGfm() {
  this.parser = gfmParser ??= createGfmParser();
}];
const tables: Options["remarkPlugins"] = [function remarkTables() {
  const data = this.data();
  (data.micromarkExtensions ??= []).push(gfmTable());
  (data.fromMarkdownExtensions ??= []).push(gfmTableFromMarkdown());
}];

// In completed prose an explicit HTTP destination is not a bare URL.
// Mask only closed links with simple labels and single-backtick literals.
// Any remaining brackets, slashes, escapes, entities or other GFM syntax
// disqualify the document. CommonMark still parses the original source.
function onlyExplicitLinks(source: string): boolean {
  if (source.length > 8192 || !source.includes("](http") || source.includes("``")) return false;
  const prose = source.replace(/`[A-Za-z0-9_./:()+ =-]+`|\[[A-Za-z0-9][A-Za-z0-9 ]*\]\((?:https?:\/\/)?[A-Za-z0-9._/-]+\)/gu, "x");
  return !/www\./iu.test(prose)
    && prose.split("\n\n").every(line => /^[A-Za-z][A-Za-z0-9 '",.!?;()*%-]*$/u.test(line));
}

// The GFM autolinker tries ordinary words as email addresses and then
// walks the tree for links. Keep all extensions for possible autolinks,
// footnotes, task lists and strikethrough. Escapes and entities can
// spell a URL after decoding.
function markdownPlugins(source: string) {
  if (/[~@\\]|\[[\s^x]|&#|&[a-z\d]+;|www\.|:\/\//iu.test(source)) return plugins;
  // An aligned single-column table can omit every pipe.
  return /\||:-|-:/u.test(source) ? tables : undefined;
}

/** A run of whole Markdown blocks within a document source. */
export interface MarkdownChunk {
  start: number;
  source: string;
}

const FENCE = /^ {0,3}(`{3,}|~{3,})/u;
const LIST_MARKER = /^(?:[-+*]|\d{1,9}[.)])(?:[ \t]|$)/u;
const HTML_BLOCK = /^ {0,3}<(?:!--|script\b|pre\b|style\b|textarea\b)/iu;
const HTML_BLOCK_END = /-->|<\/(?:script|pre|style|textarea)>/iu;
/** Link reference and footnote definitions resolve across blocks. */
const DEFINITION = /^ {0,3}\[[^\]\n]+\]:/mu;

/**
 * Split a streaming document into whole blocks that later text cannot
 * change, plus the open tail. A boundary is a blank line outside a fenced
 * code or HTML block that is followed by an unindented line which does not
 * continue a list, so every block before it is closed: parsing the chunks
 * separately yields the same tree as parsing the whole source. Boundaries
 * only move forward as the source grows, so earlier chunks keep their text.
 */
export function splitMarkdownChunks(source: string): MarkdownChunk[] {
  const chunks: MarkdownChunk[] = [];
  let chunkStart = 0;
  let fence: { char: string; length: number } | null = null;
  let html = false;
  let blank = false;
  let lineStart = 0;
  while (lineStart < source.length) {
    const newline = source.indexOf("\n", lineStart);
    const lineEnd = newline === -1 ? source.length : newline;
    const line = source.slice(lineStart, lineEnd).replace(/\r$/u, "");
    if (newline === -1) {
      // The open last line closes the blocks before it once its first
      // character rules out a list marker, fence, HTML block or indentation.
      if (!fence && !html && blank && lineStart > chunkStart && /^[^\s\-+*\d`~<]/u.test(line)) {
        chunks.push({ start: chunkStart, source: source.slice(chunkStart, lineStart) });
        chunkStart = lineStart;
      }
      break;
    }
    if (fence) {
      const close = FENCE.exec(line);
      if (close && close[1][0] === fence.char && close[1].length >= fence.length && line.trim() === close[1]) fence = null;
      blank = false;
    } else if (html) {
      if (HTML_BLOCK_END.test(line)) html = false;
      blank = false;
    } else if (!line.trim()) {
      blank = true;
    } else {
      if (blank && lineStart > chunkStart && !/^\s/u.test(line) && !LIST_MARKER.test(line)) {
        chunks.push({ start: chunkStart, source: source.slice(chunkStart, lineStart) });
        chunkStart = lineStart;
      }
      blank = false;
      const open = FENCE.exec(line);
      if (open) fence = { char: open[1][0], length: open[1].length };
      else if (HTML_BLOCK.test(line) && !HTML_BLOCK_END.test(line)) html = true;
    }
    lineStart = lineEnd + 1;
  }
  chunks.push({ start: chunkStart, source: source.slice(chunkStart) });
  return chunks;
}

/** Whether a streamed document may keep its chunked rendering once complete. */
function chunksMatchWhole(source: string): boolean {
  return !DEFINITION.test(source);
}

/** Count UTF-16 source units once per parse, including the open fence
 * prefix on every growth. This measures input size, not individual scans. */
function countParsedSource(length: number, parser: "full" | "literal" = "full"): void {
  const sink = (globalThis as { __consoleRenderCounts?: Record<string, number> }).__consoleRenderCounts;
  if (!sink) return;
  const key = parser === "literal" ? "MarkdownLiteralSourceChars" : "MarkdownFullSourceChars";
  sink[key] = (sink[key] ?? 0) + length;
  sink.MarkdownSourceChars = (sink.MarkdownSourceChars ?? 0) + length;
}

function isPlainParagraph(text: string): boolean {
  // Letters, combining marks and numbers cannot introduce Markdown.
  // Keep punctuation explicit so links, entities and escapes still parse.
  return /^\p{L}[\p{L}\p{M}\p{N} '",.!?:;()%“”‘’–—…،。！？，、-]*$/u.test(text)
    && !text.endsWith(" ") && !/www\./iu.test(text);
}

const externalLink = { target: "_blank", rel: "noopener noreferrer" };

// Accept space-delimited GFM autolinks in otherwise literal prose. Leave
// ambiguous trailing punctuation, non-ASCII hosts and other inline markup
// to remark. A final period stays outside the link and its source range.
function plainAutolinks(text: string, offset: number): ReactNode {
  if (!text.includes("://") && !text.includes("@")) return null;
  // Allow simple query pairs and tagged mailboxes. Requiring complete
  // tokens keeps escaped URLs, entities and unmatched tildes on the parser.
  const token = / (https?:\/\/[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)+(?:\/[A-Za-z0-9]+)*(?:\/?\?[A-Za-z0-9_-]+=[A-Za-z0-9]+(?:[-_][A-Za-z0-9]+)*)?|[A-Za-z0-9]+(?:[.+-][A-Za-z0-9]+)*@[A-Za-z0-9]+(?:\.[A-Za-z]+)+|(~{1,2})([A-Za-z0-9]+(?: [A-Za-z0-9]+)*)\2)(?=\.?(?: |$))/gu;
  if (!isPlainParagraph(text.replace(token, " x"))) return null;
  const children: ReactNode[] = [];
  let end = 0;
  for (const match of text.matchAll(token)) {
    const [, label, , deleted] = match;
    const start = match.index + 1;
    children.push(text.slice(end, start));
    end = start + label.length;
    if (deleted) {
      children.push(<del key={start}>{deleted}</del>);
      continue;
    }
    const email = label.includes("@");
    const url = resolveMarkdownLink(email ? "mailto:" + label : label);
    if (!url) return null;
    children.push(<a key={start} href={url} data-source-start={offset + start} data-source-end={offset + end} {...(email ? {} : externalLink)}>{label}</a>);
  }
  if (end < text.length) children.push(text.slice(end));
  return children;
}

// A single nested phrase with distinct delimiter widths and a space
// on the outside of each opener and closer has only one pairing. Reject
// adjacent delimiters and punctuation inside the phrase.
function nestedEmphasis(text: string, offset: number, allowLinks: boolean): ReactNode {
  const match = /^([^*]+) (\*{1,2})([^*]+) (\*{1,2})([^*]+)\4 ([^*]+)\2([^*]*)$/u.exec(text);
  if (!match) return null;
  const [, before, outer, left, inner, middle, right, after] = match;
  if (outer === inner
      || ![left, middle, right].every(part => /^[\p{L}\p{N}]+(?: [\p{L}\p{N}]+)*$/u.test(part))
      || (after && !/^[ .,!?;:]/u.test(after))) return null;
  // Neither side contains stars. Keep each code or link span positioned
  // relative to its original line, including after the closing delimiter.
  const prefix = simpleLine(before, offset, allowLinks);
  if (!prefix) return null;
  let suffix: ReactNode = after;
  if (!isPlainParagraph("x" + after)) {
    const next = /^([ .,!?;:]+)(\p{L}.*)$/u.exec(after);
    if (!next) return null;
    const tail = simpleLine(next[2], offset + text.length - next[2].length, allowLinks);
    if (!tail) return null;
    suffix = <>{next[1]}{tail}</>;
  }
  const Outer = outer === "*" ? "em" : "strong";
  const Inner = inner === "*" ? "em" : "strong";
  return <>{prefix} <Outer>{left} <Inner>{middle}</Inner> {right}</Outer>{suffix}</>;
}

// Match only literal code without whitespace normalization, standalone
// emphasized words and simple links. The rest must be ordinary
// prose. Leave nested markup, ambiguous delimiters and URL policies to
// the parser. Source ranges include the delimiters, as in remark.
function simpleLine(text: string, offset: number, allowLinks: boolean): ReactNode {
  if (isPlainParagraph(text)) return text;
  if (text.length > 8192 || text.includes("\n") || !/^\p{L}/u.test(text)) return null;
  if (!/[`*\[]/u.test(text)) return allowLinks ? plainAutolinks(text, offset) : null;
  if (text.includes("``")) return null;
  const span = /`([A-Za-z0-9_./:()+ =-]+)`|(\*{1,2})([A-Za-z0-9]+(?: [A-Za-z0-9]+)*)\2|\[([A-Za-z0-9]+(?: [A-Za-z0-9]+)*)\]\((https?:\/\/[A-Za-z0-9._/-]+|\.{0,2}\/[A-Za-z0-9][A-Za-z0-9._/-]*)\)/gu;
  if (!isPlainParagraph(text.replace(span, "x"))) return null;
  const children: ReactNode[] = [];
  let end = 0;
  for (const match of text.matchAll(span)) {
    const [raw, code, stars, word, label, href] = match;
    const start = match.index;
    children.push(text.slice(end, start));
    end = start + raw.length;
    if (code) {
      if (code.startsWith(" ") || code.endsWith(" ")) return null;
      children.push(<code key={start} data-source-start={offset + start} data-source-end={offset + end}>{code}</code>);
      continue;
    }
    // Space before the opener also excludes images.
    if (text[start - 1] !== " " || (end < text.length && !/[ .,!?;:]/u.test(text[end]))) return null;
    if (stars) {
      children.push(stars === "*" ? <em key={start}>{word}</em> : <strong key={start}>{word}</strong>);
    } else {
      if (!allowLinks) return null;
      const url = resolveMarkdownLink(href);
      // As in markdownComponents, local paths without a resolver render
      // just the label. Never make a relative destination navigable here.
      const position = { "data-source-start": offset + start, "data-source-end": offset + end };
      children.push(url
        ? <a key={start} href={url} {...position} {...externalLink}>{label}</a>
        : <span key={start} {...position}>{label}</span>);
    }
  }
  if (end < text.length) children.push(text.slice(end));
  return children;
}

function plainLine(text: string, offset: number, allowLinks: boolean): ReactNode {
  const line = simpleLine(text, offset, allowLinks);
  if (line || text.length > 8192 || text.includes("\n") || !text.includes("**")) return line;
  return nestedEmphasis(text, offset, allowLinks);
}

// A single quoted line is a paragraph inside a blockquote. Keep the
// quote marker in the outer source range only, including in a report
// with other block types. The parser inserts newlines around the child.
function plainParagraph(line: string, start: number, key: number, allowLinks: boolean): ReactNode {
  const quoted = line.startsWith("> ");
  const textStart = quoted ? start + 2 : start;
  const end = start + line.length;
  const text = plainLine(quoted ? line.slice(2) : line, textStart, allowLinks);
  if (!text) return null;
  const paragraph = <p key={key} className="cc-rich-paragraph" data-source-start={textStart} data-source-end={end}>{text}</p>;
  return quoted
    ? <blockquote key={key} data-source-start={start} data-source-end={end}>{"\n"}{paragraph}{"\n"}</blockquote>
    : paragraph;
}

// Accept only single-line paragraphs (optionally quoted) separated by
// exactly one empty line. Starting with a letter excludes block markers.
// Reject other markup, autolinks and trailing spaces. If any line fails,
// parse the whole document so lists, references and nested quotes keep context.
function plainParagraphs(source: string, allowLinks: boolean): ReactNode {
  // Only web links and simple relative paths have a direct rendering.
  if (source.includes("](") && (!allowLinks || /\]\((?!https?:\/\/|\.{0,2}\/)/u.test(source))) return null;
  const line = plainLine(source, 0, allowLinks);
  if (line) {
    return <p className="cc-rich-paragraph" data-source-start={0} data-source-end={source.length}>{line}</p>;
  }
  if (!source.startsWith("> ") && !source.includes("\n\n")) return null;
  const content: ReactNode[] = [];
  let start = 0;
  while (true) {
    const boundary = source.indexOf("\n\n", start);
    const end = boundary === -1 ? source.length : boundary;
    if (start) content.push("\n");
    const paragraph = plainParagraph(source.slice(start, end), start, content.length, allowLinks);
    if (!paragraph) return null;
    content.push(paragraph);
    if (boundary === -1) return content;
    start = boundary + 2;
  }
}

function isJsonDocument(source: string): boolean {
  if (!/^\s*[\[{]/u.test(source)) return false;
  try { return typeof JSON.parse(source) === "object"; } catch { return false; }
}

// Keep controls out of the document's text. Selection, quotes and search
// should see just the code, including its original indentation.
function CodeCard({ language, text, children }: { language: string; text: string; children: ReactNode }) {
  return (
    <div className="cc-rich-code-card">
      <div className="cc-rich-code-card__header">
        <span className="cc-rich-code-language" data-language={language} />
        <CopyButton text={text} label="Copy code" copiedLabel="Copied code" />
      </div>
      {children}
    </div>
  );
}

function markdownComponents(urlPolicy: MarkdownUrlPolicy | undefined, base: number): Components {
  return {
    a({ href = "", children, title, node, ...props }) {
      const url = resolveMarkdownLink(href, urlPolicy);
      if (!url) return <span {...sourcePosition(node, base)}>{children}</span>;
      const external = /^https?:\/\//iu.test(url);
      return <a {...props} href={url} title={title} {...sourcePosition(node, base)} {...(external ? externalLink : {})}>{children}</a>;
    },
    img({ src = "", alt = "", title, node }) {
      const url = resolveMarkdownImage(typeof src === "string" ? src : "", urlPolicy);
      return url
        ? <img src={url} alt={alt} title={title} loading="lazy" {...sourcePosition(node, base)} />
        : <span className="cc-markdown-image-placeholder" {...sourcePosition(node, base)}>{alt || "Image"}</span>;
    },
    p({ children, node }) { return <p className="cc-rich-paragraph" {...sourcePosition(node, base)}>{children}</p>; },
    pre({ children, node }) {
      const body = <ScrollablePre className="cc-rich-code-body" {...sourcePosition(node, base)}>{children}</ScrollablePre>;
      const code = node?.children[0];
      if (code?.type !== "element" || code.tagName !== "code") return body;
      const source = code.children[0];
      if (source?.type !== "text") return body;
      const classes = code.properties?.className;
      const language = Array.isArray(classes) ? classes.find(name => String(name).startsWith("language-")) : null;
      // mdast-util-to-hast adds one newline to non-empty code blocks.
      return <CodeCard language={language ? String(language).slice(9) : "text"} text={source.value.replace(/\n$/, "")}>{body}</CodeCard>;
    },
    code({ children, className: codeClass, node }) { return <code className={codeClass} {...sourcePosition(node, base)}>{children}</code>; },
    table({ children, node }) { return <TableWrap><table className="cc-rich-table" {...sourcePosition(node, base)}>{children}</table></TableWrap>; },
    blockquote({ children, node }) { return <blockquote {...sourcePosition(node, base)}>{children}</blockquote>; },
    li({ children, node, className: listClass }) { return <li className={listClass} {...sourcePosition(node, base)}>{children}</li>; },
  };
}

// Keep syntax only while the exact completed block remains reachable.
// Each slot holds its syntax weakly so dropping a chat releases its trees.
// Never retain a resolver, React tree, HAST, or rendered link here.
type ParsedBlock = {
  source: string;
  tree: ReturnType<NonNullable<ThisParameterType<typeof remarkParse>["parser"]>>;
};
type SyntaxSlot = {
  value: WeakMap<ConversationRichMarkdownBlock, ParsedBlock>;
  chars: number;
  weight: number;
  used: boolean;
};
const lookup = new WeakMap<ConversationRichMarkdownBlock, SyntaxSlot>();
const slots: SyntaxSlot[] = [];
const free: SyntaxSlot[] = [];
let chars = 0;
let weight = 0;
let cursor = 0;

// Sequential eviction can discard every reply just before redisplay.
// Sample across all slots and give each hit one second chance. The fixed
// sequence makes the same navigation trace repeatable across runs.
function evictSyntax() {
  for (;;) {
    cursor = (Math.imul(cursor, 1664525) + 1013904223) >>> 0;
    const i = Math.floor((cursor / 0x100000000) * slots.length);
    const victim = slots[i];
    if (victim.used) {
      victim.used = false;
      continue;
    }
    chars -= victim.chars;
    weight -= victim.weight;
    // Old keys can still point here. A fresh weak map ensures only the
    // next owner can read this slot, even when the source text is equal.
    victim.value = new WeakMap();
    free.push(victim);
    slots[i] = slots[slots.length - 1];
    slots.pop();
    return;
  }
}

const maxBlockWeight = 512;

// Drop only positions that markdownComponents never exposes. Keep link,
// image and footnote references and definitions that become anchors or
// list items. The parser has already finished its GFM transformations.
const unusedPositions = new Set([
  "text", "strong", "emphasis", "delete", "break", "thematicBreak",
  "heading", "list", "tableRow", "tableCell",
]);

// Short tables can contain thousands of nodes. Soft breaks can retain
// many string fragments even when the parser emits just one text node.
function compactAndWeighSyntax(tree: ParsedBlock["tree"]): number {
  if (!("children" in tree) || !Array.isArray(tree.children)) return maxBlockWeight + 1;
  const pending: (readonly ParsedBlock["tree"][])[] = [tree.children];
  let score = 1 + (tree.position?.end.line ?? 1);
  while (pending.length && score <= maxBlockWeight) {
    const children = pending.pop();
    if (!children) continue;
    score += children.length;
    if (score > maxBlockWeight) break;
    for (const child of children) {
      if (!child || typeof child !== "object") continue;
      if (unusedPositions.has(child.type)) child.position = undefined;
      if ("children" in child && Array.isArray(child.children)) pending.push(child.children);
    }
  }
  return score;
}

// A tight list renders each item's text without a paragraph wrapper.
// Accept single-line items with at most one level of aligned dash bullets.
// Loose lists, continuations and other markup require the full parser.
function plainList(lines: string[], offsets: number[], first: number, allowLinks: boolean) {
  const ordered = lines[first].startsWith("1. ");
  const List = ordered ? "ol" : "ul";
  const items: ReactNode[] = ["\n"];
  let i = first;
  while (lines[i]) {
    const marker = (ordered ? /^\d{1,9}\. /u : /^- /u).exec(lines[i])?.[0];
    if (!marker) return;
    const text = plainLine(lines[i].slice(marker.length), offsets[i] + marker.length, allowLinks);
    if (!text) return;
    const start = offsets[i++];
    const bullet = " ".repeat(marker.length) + "- ";
    const nested: ReactNode[] = [];
    while (lines[i]?.startsWith(bullet)) {
      const child = plainLine(lines[i].slice(bullet.length), offsets[i] + bullet.length, allowLinks);
      if (!child) return;
      nested.push(<li key={i} data-source-start={offsets[i] + marker.length} data-source-end={offsets[i + 1] - 1}>{child}</li>, "\n");
      i++;
    }
    items.push(<li key={start} data-source-start={start} data-source-end={offsets[i] - 1}>
      {text}{nested.length ? <>{"\n"}<ul>{"\n"}{nested}</ul>{"\n"}</> : null}
    </li>, "\n");
  }
  if (LIST_MARKER.test(lines[i + 1] ?? "")) return;
  return { next: i, element: <List key={first}>{items}</List> };
}

// GFM trims the spaces between a cell and its pipes. Only accept a
// single, unambiguous span filling the cell. A code range includes its
// backticks but excludes that padding, even after earlier padded cells.
function tableCellContent(cell: string, offset: number): ReactNode {
  if (/^[A-Za-z0-9 '",.!?:;()%-]*$/u.test(cell) && !/www\./iu.test(cell)) return cell.trim();
  const code = /^ *`([A-Za-z0-9_./:()+ =-]+)` *$/u.exec(cell)?.[1];
  if (code && !code.startsWith(" ") && !code.endsWith(" ")) {
    const start = offset + cell.indexOf("`");
    return <code data-source-start={start} data-source-end={start + code.length + 2}>{code}</code>;
  }
  const strong = /^ *\*\*([A-Za-z0-9]+(?: [A-Za-z0-9]+)*)\*\* *$/u.exec(cell)?.[1];
  return strong ? <strong>{strong}</strong> : null;
}

// Completed replies often have just headings or a code example. Accept
// unindented blocks separated by a blank line. If any block needs inline
// parsing, give the entire source to remark. Emit the same source offsets
// and controls directly, avoiding conversion through two more trees on a
// remount or interrupted render. No rendered content or policy is retained.
function plainBlockDocument(source: string, allowLinks: boolean): ReactNode {
  // Long examples can be mostly literal code. Bound the speculative
  // work independently of the smaller cache budget for parsed syntax.
  if (source.length > 64 * 1024 || /[\r\0]/u.test(source)) return null;
  const table = source.includes("\n|");
  if (!table && !/(?:^|\n\n)(?:1\. |- |#{1,6} )/u.test(source) && !source.includes("\n\n```")) return null;
  let structured = table;
  // Avoid building a long report twice when it ends with references.
  if (source.length > 8192 && DEFINITION.test(source)) return null;
  const maxLines = 2048;
  const lines = source.split("\n", maxLines + 1);
  if (lines.length > maxLines) return null;
  // A final LF closes the last line. It isn't a blank separator and
  // doesn't belong in the source range of the final block.
  if (lines.at(-1) === "") lines.pop();
  const offsets = [0];
  for (const line of lines) offsets.push(offsets[offsets.length - 1] + line.length + 1);
  const children: ReactNode[] = [];
  for (let i = 0; i < lines.length;) {
    const first = i;
    const line = lines[i];
    if (first) children.push("\n");
    const position = () => ({ "data-source-start": offsets[first], "data-source-end": offsets[i] - 1 });
    if (line.startsWith("- ") || line.startsWith("1. ")) {
      const list = plainList(lines, offsets, first, allowLinks);
      if (!list) return;
      children.push(list.element);
      i = list.next;
      structured = true;
    } else if (line.startsWith("|")) {
      const delimiter = lines[first + 1];
      if (!delimiter || !/^\|(?: *:?-+:? *\|)+$/u.test(delimiter)) return;
      const align = delimiter.slice(1, -1).split("|").map(cell => {
        const marker = cell.trim();
        if (marker.startsWith(":")) return marker.endsWith(":") ? "center" : "left";
        return marker.endsWith(":") ? "right" : null;
      });
      const rows = [];
      for (; lines[i]; i++) {
        if (i === first + 1) continue;
        const row = lines[i];
        if (row.length < 3 || !row.startsWith("|") || !row.endsWith("|")) return;
        const cells = row.slice(1, -1).split("|");
        if (cells.length !== align.length) return;
        const Cell = i === first ? "th" : "td";
        const columns = [];
        let offset = offsets[i] + 1;
        for (let column = 0; column < cells.length; column++) {
          const cell = cells[column];
          const content = tableCellContent(cell, offset);
          if (content === null) return;
          const textAlign = align[column];
          columns.push(<Cell key={column} style={textAlign ? { textAlign } : undefined}>{content}</Cell>);
          offset += cell.length + 1;
        }
        rows.push(<tr key={i}>{columns}</tr>);
      }
      children.push(<TableWrap key={first}><table className="cc-rich-table" {...position()}>
        <thead>{rows[0]}</thead>
        {rows.length > 1 ? <tbody>{rows.slice(1)}</tbody> : null}
      </table></TableWrap>);
    } else if (line.startsWith("```")) {
      if (!/^```[A-Za-z0-9_+.-]*$/u.test(line)) return;
      i++;
      while (i < lines.length && !lines[i].includes("```")) i++;
      if (lines[i] !== "```") return;
      const value = lines.slice(first + 1, i).join("\n");
      // A fence by itself already has a literal parser.
      if (first) structured = true;
      const language = line.slice(3);
      i++;
      children.push(<CodeCard key={first} language={language || "text"} text={value}>
        <ScrollablePre className="cc-rich-code-body" {...position()}>
          <code className={language ? `language-${language}` : undefined} {...position()}>{value ? value + "\n" : ""}</code>
        </ScrollablePre>
      </CodeCard>);
    } else {
      const heading = /^#{1,6} /u.exec(line)?.[0];
      if (heading) {
        const value = plainLine(line.slice(heading.length), offsets[i] + heading.length, allowLinks);
        if (!value) return;
        structured = true;
        const Heading = (["h1", "h2", "h3", "h4", "h5", "h6"] as const)[heading.length - 2];
        children.push(<Heading key={first}>{value}</Heading>);
      } else {
        const paragraph = plainParagraph(line, offsets[i], first, allowLinks);
        if (!paragraph) return;
        children.push(paragraph);
      }
      i++;
    }
    if (i === lines.length) return structured ? children : null;
    if (lines[i++] !== "") return;
  }
}

// An unindented fence with a simple language has literal content. While
// streaming, accept only a still-open fence. For a saved reply, require the
// first possible closer to occupy the final line by itself. ReactMarkdown
// still owns the components, including selection and copy state.
function literalFence(source: string, completed: boolean, offset: number): Options["remarkPlugins"] {
  const opener = /^```([A-Za-z0-9_+.-]*)\n/u.exec(source.slice(offset));
  if (!opener || /[\r\0]/u.test(source)) return;
  const body = offset + opener[0].length;
  const close = source.indexOf("```", body);
  const last = source.endsWith("\n") ? source.length - 1 : source.length;
  if (completed) {
    if (close !== last - 3 || source[close - 1] !== "\n") return;
  } else if (close !== -1) return;

  return [function codeFence() {
    this.parser = () => {
      countParsedSource(source.length, "literal");
      const end = completed ? last : source.length;
      const first = offset ? 2 : 1;
      let line = first + 1;
      let start = body;
      for (let i = source.indexOf("\n", start); i !== -1 && i < end; i = source.indexOf("\n", start)) {
        line++;
        start = i + 1;
      }
      const position = {
        start: { line: first, column: 1, offset },
        end: { line, column: end - start + 1, offset: end },
      };
      const value = source.slice(body, completed ? close - 1 : last);
      const code = { type: "code" as const, lang: opener[1] || null, meta: null, value, position };
      // A final newline belongs to the document but not to the closing fence.
      const root = end === source.length ? position : {
        start: position.start, end: { line: line + 1, column: 1, offset: source.length },
      };
      if (!offset) return { type: "root" as const, children: [code], position: root };
      const startPoint = { line: 1, column: 1, offset: 0 };
      const intro = { start: startPoint, end: { line: 1, column: offset, offset: offset - 1 } };
      const text = { type: "text" as const, value: source.slice(0, offset - 1), position: intro };
      const paragraph = { type: "paragraph" as const, children: [text], position: intro };
      return { type: "root" as const, children: [paragraph, code], position: { start: startPoint, end: root.end } };
    };
  }];
}

function documentPlugins(source: string, block?: ConversationRichMarkdownBlock): Options["remarkPlugins"] {
  if (source.startsWith("```")) {
    const fence = literalFence(source, Boolean(block), 0);
    if (fence) return fence;
  }
  // A fence can interrupt a plain paragraph with only one newline.
  // Keep both nodes in the same part as the opener and closer arrive.
  if (!block) {
    const newline = source.indexOf("\n");
    if (newline > 0 && newline < 8192 && source.startsWith("```", newline + 1)
        && isPlainParagraph(source.slice(0, newline))) {
      const fence = literalFence(source, false, newline + 1);
      if (fence) return fence;
    }
  }
  const syntaxPlugins = block && onlyExplicitLinks(source) ? undefined : markdownPlugins(source);
  if (!block || source.length > 8192) {
    countParsedSource(source.length);
    return syntaxPlugins;
  }
  return [...(syntaxPlugins ?? []), function rememberDocument() {
    const parse = this.parser;
    if (!parse) return;
    this.parser = (text, file) => {
      const slot = lookup.get(block);
      const cached = slot?.value.get(block);
      if (slot && cached?.source === text) {
        slot.used = true;
        return cached.tree;
      }
      countParsedSource(text.length);
      const tree = parse(text, file);
      const score = compactAndWeighSyntax(tree);
      if (score > maxBlockWeight) return tree;
      while (weight + score > 24 * 1024 || slots.length >= 512 || chars + text.length > 256 * 1024) {
        evictSyntax();
      }
      const next: SyntaxSlot = free.pop() ?? {
        value: new WeakMap(),
        chars: 0,
        weight: 0,
        used: false,
      };
      next.value.set(block, { source: text, tree });
      next.chars = text.length;
      next.weight = score;
      lookup.set(block, next);
      slots.push(next);
      chars += text.length;
      weight += score;
      return tree;
    };
  }];
}

interface MarkdownPartProps {
  documentBlock?: ConversationRichMarkdownBlock;
  source: string;
  base: number;
  urlPolicy?: MarkdownUrlPolicy;
  clobberPrefix: string;
}

/** One parse of `source`; memoised so unchanged chunks are not parsed again. */
const MarkdownPart = memo(function MarkdownPart({ source, base, urlPolicy, clobberPrefix, documentBlock }: MarkdownPartProps) {
  const components = useMemo(() => markdownComponents(urlPolicy, base), [urlPolicy, base]);
  return <ReactMarkdown remarkPlugins={documentPlugins(source, documentBlock)} remarkRehypeOptions={{ clobberPrefix }} components={components} urlTransform={(url) => url}>{source}</ReactMarkdown>;
});

export interface ConversationMarkdownProps {
  block: ConversationRichMarkdownBlock;
  urlPolicy?: MarkdownUrlPolicy;
  className?: string;
}

export const ConversationMarkdown = memo(function ConversationMarkdown({ block, urlPolicy, className }: ConversationMarkdownProps) {
  // A document that streamed while mounted keeps its chunked rendering after
  // completion when the chunks parse the same as the whole, so completion
  // keeps every rendered node (and any selection inside it).
  const streamed = useRef(false);
  if (block.streaming) streamed.current = true;
  const plain = streamed.current ? null
    : plainParagraphs(block.source, !urlPolicy) ?? plainBlockDocument(block.source, !urlPolicy);
  let content: ReactNode;
  if (plain) {
    content = plain;
  } else if (isJsonDocument(block.source)) {
    content = (
      <CodeCard language="json" text={block.source}>
        <ScrollablePre className="cc-rich-code-body" data-source-start={0} data-source-end={block.source.length}><code className="language-json">{block.source}</code></ScrollablePre>
      </CodeCard>
    );
  } else {
    const clobberPrefix = `markdown-${encodeURIComponent(block.id)}-`;
    if (streamed.current && (block.streaming || chunksMatchWhole(block.source))) {
      // Streaming re-parsed the whole reply on every token. Closed blocks now
      // parse once; only the open tail parses again as text arrives. A
      // newline joins chunks as it joins blocks in a whole parse.
      content = splitMarkdownChunks(block.source).map((chunk, index) => (
        <Fragment key={chunk.start}>
          {index > 0 ? "\n" : null}
          <MarkdownPart source={chunk.source} base={chunk.start} urlPolicy={urlPolicy} clobberPrefix={clobberPrefix} />
        </Fragment>
      ));
    } else {
      content = <MarkdownPart documentBlock={block} source={block.source} base={0} urlPolicy={urlPolicy} clobberPrefix={clobberPrefix} />;
    }
  }
  return (
    <div
      className={["cc-markdown-document", className].filter(Boolean).join(" ")}
      data-markdown-document-id={block.id}
      data-streaming={block.streaming ? "true" : "false"}
    >
      {content}
    </div>
  );
}, (previous, next) => (
  previous.block.id === next.block.id
  && previous.block.source === next.block.source
  && previous.block.streaming === next.block.streaming
  && previous.urlPolicy === next.urlPolicy
  && previous.className === next.className
));
