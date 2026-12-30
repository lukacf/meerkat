/** The raw spelling stays searchable (including URLs and code). Index a
 * second spelling for ordinary inline Markdown without mounting offscreen
 * turns or parsing an entire conversation on the main thread. */
export function transcriptSearchText(value: string): string {
  const raw = value.toLocaleLowerCase();
  if (!/[`*_~[\n\t]/.test(raw)) return raw;
  const display = raw
    .replace(/\[([^\[\]\n]+)\]\((?:[^()\n]|\([^()\n]*\))*\)/g, "$1")
    .replace(/`+|\*{1,3}|~~|(?<![\p{L}\p{N}_])_{1,2}|_{1,2}(?![\p{L}\p{N}_])/gu, "")
    .replace(/[\n\t]/g, " ");
  return display === raw ? raw : raw + "\0" + display;
}

// One result is a message. Bound the number of DOM ranges for e.g. a
// single-character search in a very large tool output.
const MAX_RANGES = 128;
const BLOCK = "p,li,td,th,pre,h1,h2,h3,h4,h5,h6,div,blockquote,summary";

// A lowercase letter can occupy a different number of UTF-16 units from
// its source (e.g. İ). Only build an offset map in those exceptional rows.
function offsetsFor(text: string): number[] {
  const offsets: number[] = [];
  let start = 0;
  for (const point of text) {
    const lower = point.toLocaleLowerCase();
    for (let i = 0; i < lower.length; i++) offsets.push(start);
    start += point.length;
  }
  return offsets;
}

/** One range can span plain text, emphasis, links and inline code, but
 * never adjacent paragraphs or table cells. Do not mutate React's DOM. */
export function transcriptMatchRanges(row: HTMLElement, query: string): Range[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [];
  const doc = row.ownerDocument;
  const walker = doc.createTreeWalker(row, NodeFilter.SHOW_TEXT);
  const ranges: Range[] = [];
  let block: Element | null = null;
  let source = "";
  const parts: { node: Node; start: number }[] = [];
  function collect() {
    const text = source.toLocaleLowerCase().replace(/[\n\t]/g, " ");
    const offsets = text.length === source.length ? null : offsetsFor(source);
    let part = 0;
    for (let at = text.indexOf(needle); at >= 0 && ranges.length < MAX_RANGES; at = text.indexOf(needle, at + needle.length)) {
      const start = offsets?.[at] ?? at;
      // A partial match of an expanded letter still selects that letter.
      const lastUnit = offsets?.[at + needle.length - 1];
      const end = lastUnit === undefined ? at + needle.length
        : lastUnit + (source.codePointAt(lastUnit)! > 0xffff ? 2 : 1);
      if (end > source.length) break;
      while (part + 1 < parts.length && parts[part + 1]!.start <= start) part++;
      const first = parts[part]!;
      while (part + 1 < parts.length && parts[part + 1]!.start < end) part++;
      const last = parts[part]!;
      const range = doc.createRange();
      range.setStart(first.node, start - first.start);
      range.setEnd(last.node, end - last.start);
      ranges.push(range);
    }
    source = "";
    parts.length = 0;
  }
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const parent = node.parentElement;
    if (!node.nodeValue || !parent || parent.closest('[hidden], [aria-hidden="true"]')) continue;
    const next = parent.closest(BLOCK);
    if (block !== next && parts.length) collect();
    if (ranges.length >= MAX_RANGES) break;
    block = next;
    parts.push({ node, start: source.length });
    source += node.nodeValue;
  }
  if (parts.length) collect();
  return ranges;
}
