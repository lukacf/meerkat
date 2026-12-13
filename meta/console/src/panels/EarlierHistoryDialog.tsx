import React from "react";
import { Button, IconButton } from "@console-components";
import type { ConversationTimelineEntry } from "@console-core";
import { Icon } from "../icon";
import { useModalDialog } from "../../../packages/console-components/src/panel-kit/use-modal-dialog";
import { TranscriptFindBar } from "./TranscriptFindBar";

interface HistoryPage {
  before: string | null;
  entries: ConversationTimelineEntry[];
}

export interface EarlierHistory {
  atLimit: boolean;
  before: string;
  load: (before: string) => Promise<HistoryPage>;
}

const SEARCH_PAGES = 5;
type IndexPage = (entries: ConversationTimelineEntry[]) => (query: string) => string[];
type Request = { trail: string[]; search: string };
type Result = { trail: string[]; page: HistoryPage; checked: number; search: string };
const noMatches = () => [];

/** Beyond the live log, only one page stays in memory. Keep the boundaries
 * for returning to newer pages, never their messages or any live controls. */
export function EarlierHistoryDialog({ source, agentLabel, initialQuery, indexPage, onClose, children }: {
  source: EarlierHistory;
  agentLabel: string;
  initialQuery: string;
  indexPage: IndexPage;
  onClose: () => void;
  children: (entries: ConversationTimelineEntry[]) => React.ReactNode;
}) {
  const title = React.useId();
  const close = React.useRef<HTMLButtonElement>(null);
  const dialog = useModalDialog(close);
  const body = React.useRef<HTMLDivElement>(null);
  const input = React.useRef<HTMLInputElement>(null);
  const reader = React.useRef({ load: source.load, indexPage });
  reader.current = { load: source.load, indexPage };
  // Freeze the boundary when the dialog opens. The live log can advance.
  const [start] = React.useState(source.before);
  const [query, setQuery] = React.useState(initialQuery);
  const [request, setRequest] = React.useState<Request | null>({ trail: [start], search: initialQuery.trim() });
  const [failed, setFailed] = React.useState<Request | null>(null);
  const [result, setResult] = React.useState<Result | null>(null);
  const [reading, setReading] = React.useState(1);
  const latest = React.useRef<Result | null>(null);
  const fromOlder = React.useRef(false);

  React.useEffect(() => {
    if (!request) return;
    let active = true;
    const search = request.search;
    let trail = request.trail;
    async function read() {
      try {
        for (let checked = 1; active; checked++) {
          const page = await reader.current.load(trail[trail.length - 1]!);
          if (!active) return;
          const before = page.before;
          if (before && trail.includes(before)) throw new Error("Repeated history cursor");
          const landed = { trail, page, checked, search };
          latest.current = landed;
          // A page is also the unit of search. Stop on the first hit,
          // on exhaustion, or at the per-click budget. Render only once.
          if (!search || !before || checked >= SEARCH_PAGES || reader.current.indexPage(page.entries)(search).length) {
            setResult(landed);
            setRequest(null);
            return;
          }
          trail = [...trail, before];
          setReading(trail.length);
        }
      } catch {
        if (!active) return;
        setFailed({ trail, search });
        setRequest(null);
      }
    }
    void read();
    return () => { active = false; };
  }, [request]);

  const loading = !!request;
  const scanning = !!request?.search;
  const trail = failed?.trail ?? result?.trail ?? [];
  const page = result?.page;
  const older = result ? page?.before : start;
  const find = React.useMemo(() => page ? indexPage(page.entries) : noMatches, [indexPage, page]);
  React.useLayoutEffect(() => {
    if (!page || !body.current) return;
    // Meet the message just beyond the page we left.
    body.current.scrollTop = fromOlder.current ? 0 : body.current.scrollHeight;
  }, [page]);
  function navigate(next: string[], search = "") {
    // The paging buttons become disabled on request. Move keyboard focus
    // before then so Page Up/Down keep working when the results arrive.
    (search ? input : body).current?.focus({ preventScroll: true });
    fromOlder.current = next.length < trail.length;
    setFailed(null);
    setResult(null);
    setReading(next.length);
    setRequest({ trail: next, search });
  }
  function stop() {
    input.current?.focus({ preventScroll: true });
    setRequest(null);
    setResult(latest.current);
  }
  const action = scanning ? (
    <button className="conv__find-earlier" type="button" onClick={stop}>Stop search</button>
  ) : older && query.trim() && !failed ? (
    <button
      aria-label="Search earlier messages"
      className="conv__find-earlier"
      disabled={loading}
      title={`Search up to ${SEARCH_PAGES} earlier pages`}
      type="button"
      onClick={() => navigate([...trail, older], query.trim())}
    >Search earlier</button>
  ) : null;
  const checked = result && result.search === query.trim() && result.checked > 1
    ? `Checked pages ${trail.length - result.checked + 1}–${trail.length}` : null;
  return (
    <dialog
      className="conv-history"
      aria-labelledby={title}
      ref={dialog}
      onCancel={event => { event.preventDefault(); onClose(); }}
      onKeyDown={event => {
        if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === "f") {
          event.preventDefault();
          event.stopPropagation();
          input.current?.focus();
          input.current?.select();
        }
        if (event.key === "Escape" && !event.nativeEvent.isComposing && !event.defaultPrevented) {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="conv-history__header">
        <h2 id={title}>Earlier history · {agentLabel}</h2>
        <IconButton ref={close} label="Close earlier history" icon={<Icon name="i-close" />} onClick={onClose} />
      </div>
      <TranscriptFindBar
        inputRef={input}
        query={query}
        onChange={value => {
          if (scanning) stop();
          setQuery(value);
        }}
        bodyRef={body}
        page={trail.at(-1)}
        find={find}
        loading={loading || !!failed || !page}
        action={action}
      />
      <div className="conv-history__nav">
        <Button size="sm" disabled={!older || loading || !!failed} onClick={() => { if (older) navigate([...trail, older]); }}>Older</Button>
        <span role="status">{scanning ? `Searching page ${reading}…` : loading ? "Loading history…" : trail.length ? `Page ${trail.length}` : "Search stopped"}</span>
        <Button size="sm" disabled={loading || trail.length < 2} onClick={() => navigate(trail.slice(0, -1))}>Newer</Button>
      </div>
      <div
        className="conv-history__body"
        role="region"
        aria-label="Earlier messages"
        aria-busy={loading}
        tabIndex={0}
        ref={body}
      >
        {failed && (
          <div className="conv-history__message" role="alert">
            Couldn’t load this page.
            <Button size="sm" onClick={() => navigate(failed.trail, failed.search === query.trim() ? failed.search : "")}>Try again</Button>
          </div>
        )}
        {loading && <div className="conv-history__message" aria-hidden="true">{scanning ? "Searching earlier messages…" : "Loading history…"}</div>}
        {!page && !failed && !loading && <div className="conv-history__message">Choose Older to read the first page.</div>}
        {page && (page.entries.length ? children(page.entries) : (
          <p className="conv-history__message">{older ? "No messages on this page." : "You’ve reached the beginning of the conversation."}</p>
        ))}
      </div>
      <div className="conv-history__footer">
        <span role="status">{checked ?? (page && !older ? "Beginning of history" : "Read-only")}</span>
        <Button size="sm" onClick={onClose}>Back to live chat</Button>
      </div>
    </dialog>
  );
}
